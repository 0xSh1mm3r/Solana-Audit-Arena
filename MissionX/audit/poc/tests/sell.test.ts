// Behaviour tests for src/instructions/sell.rs (not tied to a finding).
import { test } from "node:test";
import assert from "node:assert/strict";
import { SystemProgram, type Keypair } from "@solana/web3.js";
import {
  advanceTime,
  anchorErrorName,
  ata,
  big,
  BPS,
  buy,
  createMission,
  fetchConfig,
  fullSolReserve,
  fullTokenReserve,
  getAmountOut,
  lamports,
  moderateAccounts,
  newTrader,
  parseEvents,
  sell,
  sellIx,
  send,
  sendExpectFail,
  setupProtocol,
  snapshot,
  tradableMission,
  type Env,
  type Mission,
} from "../helpers/index.js";

const TOKEN = 1_000_000_000n; // 9 decimals
const TX_FEE = 5_000n; // one signature

/** Tries to sell and checks that nothing moved. `error` is an anchor error name or a log fragment. */
async function expectSellError(env: Env, mission: Mission, trader: Keypair, amount: bigint, minOut: bigint, error: string) {
  const before = snapshot(env, mission, trader);
  const res = sendExpectFail(env.svm, [await sellIx(env, mission, trader.publicKey, amount, minOut)], [trader]);
  const logs = res.meta().logs();
  assert.ok(anchorErrorName(res) === error || logs.some((l) => l.includes(error)), `expected ${error}:\n${logs.join("\n")}`);
  const after = snapshot(env, mission, trader);
  assert.equal(after.traderTokens, before.traderTokens, "no tokens moved");
  assert.equal(after.missionSol, before.missionSol, "no SOL moved");
  assert.equal(after.reserve0, before.reserve0, "reserve0 unchanged");
  assert.equal(after.reserve1, before.reserve1, "reserve1 unchanged");
}

async function ban(env: Env, mission: Mission, banSell: boolean) {
  const ix = await env.program.methods.banActive(banSell).accountsStrict(moderateAccounts(env, mission)).instruction();
  send(env.svm, [ix], [env.moderator]);
}

/** Tradable mission where `trader` already holds 10M tokens. */
async function missionWithHolder(env: Env) {
  const mission = await tradableMission(env);
  const trader = newTrader(env, mission.mint);
  await buy(env, mission, trader, 10_000_000n * TOKEN);
  return { mission, trader };
}

test("sell: moves SOL, tokens and the fee exactly as the curve prescribes", async () => {
  const env = await setupProtocol();
  const { mission, trader } = await missionWithHolder(env);
  const amount = 4_000_000n * TOKEN;

  const before = snapshot(env, mission, trader);
  const out = getAmountOut(amount, fullTokenReserve(before.state), fullSolReserve(before.state));
  const fee = (out * big(fetchConfig(env).tradeFeeBps)) / BPS;
  const res = await sell(env, mission, trader, amount);
  const after = snapshot(env, mission, trader);

  assert.equal(before.traderTokens - after.traderTokens, amount);
  assert.equal(after.vaultTokens - before.vaultTokens, amount);
  assert.equal(after.reserve1 - before.reserve1, amount);
  assert.equal(before.reserve0 - after.reserve0, out);
  assert.equal(before.missionSol - after.missionSol, out);
  assert.equal(after.feeSol - before.feeSol, fee);
  assert.equal(after.traderSol - before.traderSol, out - fee - TX_FEE, "fee is taken from the proceeds");
  assert.ok(parseEvents(env.program, res).some((e) => e.name.toLowerCase() === "missionxtrade"));
});

test("sell: min_out is an inclusive limit on the curve price, before the trade fee", async () => {
  const env = await setupProtocol();
  const { mission, trader } = await missionWithHolder(env);
  const amount = 4_000_000n * TOKEN;
  const { state } = snapshot(env, mission, trader);
  const out = getAmountOut(amount, fullTokenReserve(state), fullSolReserve(state));

  await expectSellError(env, mission, trader, amount, out + 1n, "SlippageLimit");

  const before = lamports(env.svm, trader.publicKey);
  await sell(env, mission, trader, amount, out);
  const received = lamports(env.svm, trader.publicKey) - before + TX_FEE;
  assert.ok(received < out, "the trader receives less than min_out because of the fee");
});

test("sell: impossible on a new mission and on a tradable one with empty reserve0", async () => {
  const env = await setupProtocol();
  const created = await createMission(env);
  await expectSellError(env, created, newTrader(env, created.mint), TOKEN, 0n, "MissionxNotTradable");

  // trading is open, but nobody has bought yet: there are no tokens to sell
  const tradable = await tradableMission(env);
  const trader = newTrader(env, tradable.mint);
  assert.equal(snapshot(env, tradable, trader).reserve0, 0n);
  await expectSellError(env, tradable, trader, TOKEN, 0n, "insufficient funds");
});

test("sell: after the first buy a holder cannot take more than reserve0", async () => {
  const env = await setupProtocol();
  const { mission, trader } = await missionWithHolder(env);
  const { traderTokens, reserve0 } = snapshot(env, mission, trader);

  // This amount makes sol_out > reserve0, so reserve0 wraps inside the handler,
  // but the token transfer fails and the whole transaction is rolled back.
  await expectSellError(env, mission, trader, traderTokens * 2n, 0n, "insufficient funds");

  // selling everything leaves only the lamport rounded up by buy
  await sell(env, mission, trader, traderTokens);
  const after = snapshot(env, mission, trader);
  assert.ok(reserve0 > 0n);
  assert.ok(after.reserve0 >= 0n && after.reserve0 <= 1n, `reserve0 = ${after.reserve0}`);
});

test("sell: random trading never takes more SOL than reserve0 holds", async () => {
  const env = await setupProtocol();
  const mission = await tradableMission(env);
  const traders = [1, 2, 3].map(() => newTrader(env, mission.mint));
  const base = snapshot(env, mission, traders[0]).missionSol; // rent + payout

  let seed = 42n; // deterministic LCG
  const random = (max: bigint) => (seed = (seed * 6364136223846793005n + 1442695040888963407n) % 2n ** 64n) % max;
  const check = () => {
    const s = snapshot(env, mission, traders[0]);
    assert.ok(s.reserve0 < 2n ** 63n, "reserve0 wrapped");
    assert.equal(s.missionSol, base + s.reserve0, "the PDA holds rent + payout + reserve0");
  };

  for (let i = 0; i < 90; i++) {
    const trader = traders[i % traders.length];
    const held = snapshot(env, mission, trader).traderTokens;
    if (random(2n) === 0n || held === 0n) await buy(env, mission, trader, 1n + random(20_000_000n * TOKEN));
    else await sell(env, mission, trader, 1n + random(held));
    check();
  }
  for (const trader of traders) {
    const held = snapshot(env, mission, trader).traderTokens;
    if (held > 0n) await sell(env, mission, trader, held);
    check();
  }
  assert.ok(snapshot(env, mission, traders[0]).reserve0 <= 200n, "only rounding dust is left");
});

test("sell: allowed after ban_active(false), rejected after ban_active(true)", async () => {
  const env = await setupProtocol();
  const { mission, trader } = await missionWithHolder(env);
  await ban(env, mission, false);
  await sell(env, mission, trader, TOKEN);
  await ban(env, mission, true);
  await expectSellError(env, mission, trader, TOKEN, 0n, "MissionxNotTradable");
});

test("sell: rejected while the protocol is disabled", async () => {
  const env = await setupProtocol();
  const { mission, trader } = await missionWithHolder(env);
  const ix = await env.program.methods
    .setOptions(
      null, false, null, null, null, null, null, null, null, null,
      null, null, null, null, null, null, null, null, null,
    )
    .accountsStrict({ owner: env.owner.publicKey, config: env.config, systemProgram: SystemProgram.programId })
    .instruction();
  send(env.svm, [ix], [env.owner]);
  await expectSellError(env, mission, trader, TOKEN, 0n, "NotEnabled");
});

test("sell: a failed mission can be sold until the grace period ends", async () => {
  const env = await setupProtocol();
  const { mission, trader } = await missionWithHolder(env);
  await ban(env, mission, false);
  const ix = await env.program.methods
    .switchBanToFailed(false)
    .accountsStrict(moderateAccounts(env, mission))
    .instruction();
  send(env.svm, [ix], [env.moderator]);

  advanceTime(env.svm, big(fetchConfig(env).failGracePeriod));
  await sell(env, mission, trader, TOKEN);
  advanceTime(env.svm, 1);
  await expectSellError(env, mission, trader, TOKEN, 0n, "FailedMissionxTradeGracePeriodExpired");
});

test("sell: another user's tokens cannot be sold", async () => {
  const env = await setupProtocol();
  const { mission, trader: victim } = await missionWithHolder(env);
  const attacker = newTrader(env, mission.mint);
  const ix = await sellIx(env, mission, attacker.publicKey, TOKEN, 0n);
  const own = ata(attacker.publicKey, mission.mint);
  ix.keys.find((k) => k.pubkey.equals(own))!.pubkey = ata(victim.publicKey, mission.mint);
  assert.equal(anchorErrorName(sendExpectFail(env.svm, [ix], [attacker])), "ConstraintTokenOwner");
});
