// Behaviour tests for src/instructions/buy.rs (not tied to a finding).
import { test } from "node:test";
import assert from "node:assert/strict";
import { SystemProgram, type Keypair } from "@solana/web3.js";
import {
  advanceTime,
  anchorErrorName,
  big,
  BPS,
  buy,
  buyIx,
  createMission,
  fetchConfig,
  fullSolReserve,
  fullTokenReserve,
  getAmountIn,
  getAmountOut,
  lamports,
  moderateAccounts,
  newTrader,
  openMission,
  parseEvents,
  send,
  sendExpectFail,
  setupProtocol,
  snapshot,
  tradableMission,
  type Env,
  type Mission,
} from "../helpers/index.js";

const TOKEN = 1_000_000_000n; // 9 decimals
const U64_MAX = 2n ** 64n - 1n;
const TX_FEE = 5_000n; // one signature

async function expectBuyError(env: Env, mission: Mission, trader: Keypair, amount: bigint, payCap: bigint, error: string) {
  const before = snapshot(env, mission, trader);
  const res = sendExpectFail(env.svm, [await buyIx(env, mission, trader.publicKey, amount, payCap)], [trader]);
  assert.equal(anchorErrorName(res), error);
  const after = snapshot(env, mission, trader);
  assert.equal(after.traderTokens, before.traderTokens, "no tokens moved");
  assert.equal(after.reserve0, before.reserve0, "reserves unchanged");
}

async function ban(env: Env, mission: Mission) {
  const ix = await env.program.methods.banActive(false).accountsStrict(moderateAccounts(env, mission)).instruction();
  send(env.svm, [ix], [env.moderator]);
}

test("buy: moves SOL, tokens and the fee exactly as the curve prescribes", async () => {
  const env = await setupProtocol();
  const mission = await tradableMission(env);
  const trader = newTrader(env, mission.mint);
  const amount = 1_000_000n * TOKEN;

  // the second purchase starts from a non-empty reserve0 and must cost more
  let previousSpend = 0n;
  for (let i = 0; i < 2; i++) {
    const before = snapshot(env, mission, trader);
    const spend = getAmountIn(amount, fullSolReserve(before.state), fullTokenReserve(before.state));
    const fee = (spend * big(fetchConfig(env).tradeFeeBps)) / BPS;

    const res = await buy(env, mission, trader, amount);
    const after = snapshot(env, mission, trader);

    assert.equal(after.traderTokens - before.traderTokens, amount);
    assert.equal(before.vaultTokens - after.vaultTokens, amount);
    assert.equal(before.reserve1 - after.reserve1, amount);
    assert.equal(after.reserve0 - before.reserve0, spend);
    assert.equal(after.missionSol - before.missionSol, spend, "the state PDA holds the spent SOL");
    assert.equal(after.feeSol - before.feeSol, fee, "fee goes to fee_recipient");
    assert.equal(before.traderSol - after.traderSol, spend + fee + TX_FEE, "fee is charged on top");
    assert.deepEqual(after.state.tradeStatus, { open: {} });
    assert.ok(spend > previousSpend, "price grows with every purchase");
    previousSpend = spend;

    const trade = parseEvents(env.program, res).find((e) => e.name.toLowerCase() === "missionxtrade");
    assert.ok(trade, "MissionxTrade event emitted");
  }
});

test("buy: pay_cap is an inclusive limit on the curve price, excluding the trade fee", async () => {
  const env = await setupProtocol();
  const mission = await tradableMission(env);
  const trader = newTrader(env, mission.mint);
  const amount = 1_000_000n * TOKEN;
  const { state } = snapshot(env, mission, trader);
  const spend = getAmountIn(amount, fullSolReserve(state), fullTokenReserve(state));

  await expectBuyError(env, mission, trader, amount, spend - 1n, "SlippageLimit");

  const before = lamports(env.svm, trader.publicKey);
  await buy(env, mission, trader, amount, spend);
  const paid = before - lamports(env.svm, trader.publicKey) - TX_FEE;
  assert.ok(paid > spend, "the trader pays more than pay_cap because of the fee");
});

test("buy: a purchase crossing migration_threshold is clamped and stops trading", async () => {
  const env = await setupProtocol();
  const mission = await tradableMission(env);
  const trader = newTrader(env, mission.mint);

  await buy(env, mission, trader, 100_000_000n * TOKEN);
  const before = snapshot(env, mission, trader);
  assert.deepEqual(before.state.tradeStatus, { open: {} });

  const threshold = big(before.state.migrationThreshold);
  const requested = 900_000_000n * TOKEN;
  const spend = threshold - before.reserve0;
  const received = getAmountOut(spend, fullSolReserve(before.state), fullTokenReserve(before.state));
  const fee = (spend * big(fetchConfig(env).tradeFeeBps)) / BPS;
  assert.ok(received < requested);

  await buy(env, mission, trader, requested);
  const after = snapshot(env, mission, trader);
  assert.equal(after.reserve0, threshold, "reserve0 lands exactly on the threshold");
  assert.equal(after.traderTokens - before.traderTokens, received);
  assert.equal(before.reserve1 - after.reserve1, received);
  assert.equal(before.traderSol - after.traderSol, spend + fee + TX_FEE, "only the clamped amount is charged");
  assert.deepEqual(after.state.tradeStatus, { migrationRequired: {} });

  await expectBuyError(env, mission, trader, TOKEN, U64_MAX, "MissionxNotTradable");
});

test("buy: rejected before a player accepts the mission", async () => {
  const env = await setupProtocol();
  const mission = await createMission(env);
  const trader = newTrader(env, mission.mint);
  await expectBuyError(env, mission, trader, TOKEN, U64_MAX, "MissionxNotTradable");
  await openMission(env, mission);
  await expectBuyError(env, mission, trader, TOKEN, U64_MAX, "MissionxNotTradable");
});

test("buy: rejected while the mission is blocked", async () => {
  const env = await setupProtocol();
  const mission = await tradableMission(env);
  const trader = newTrader(env, mission.mint);
  await ban(env, mission);
  await expectBuyError(env, mission, trader, TOKEN, U64_MAX, "MissionxBlocked");
});

test("buy: rejected while the protocol is disabled", async () => {
  const env = await setupProtocol();
  const mission = await tradableMission(env);
  const trader = newTrader(env, mission.mint);
  const ix = await env.program.methods
    .setOptions(
      null, false, null, null, null, null, null, null, null, null,
      null, null, null, null, null, null, null, null, null,
    )
    .accountsStrict({ owner: env.owner.publicKey, config: env.config, systemProgram: SystemProgram.programId })
    .instruction();
  send(env.svm, [ix], [env.owner]);
  await expectBuyError(env, mission, trader, TOKEN, U64_MAX, "NotEnabled");
});

test("buy: a failed mission stays tradable until the grace period ends", async () => {
  const env = await setupProtocol();
  const mission = await tradableMission(env);
  const trader = newTrader(env, mission.mint);
  await ban(env, mission);
  const ix = await env.program.methods
    .switchBanToFailed(false)
    .accountsStrict(moderateAccounts(env, mission))
    .instruction();
  send(env.svm, [ix], [env.moderator]);

  advanceTime(env.svm, big(fetchConfig(env).failGracePeriod));
  await buy(env, mission, trader, TOKEN); // the last second is still allowed
  advanceTime(env.svm, 1);
  await expectBuyError(env, mission, trader, TOKEN, U64_MAX, "FailedMissionxTradeGracePeriodExpired");
});

test("buy: fee_recipient cannot be replaced", async () => {
  const env = await setupProtocol();
  const mission = await tradableMission(env);
  const trader = newTrader(env, mission.mint);
  const ix = await buyIx({ ...env, feeRecipient: trader }, mission, trader.publicKey, TOKEN, U64_MAX);
  assert.equal(anchorErrorName(sendExpectFail(env.svm, [ix], [trader])), "ConstraintAddress");
});
