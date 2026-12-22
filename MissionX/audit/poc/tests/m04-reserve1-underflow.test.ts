// M-04: buy() prices tokens from v1 + reserve1 but only reserve1 is for sale, and
// `reserve1 -= effective_buy_amount` is unchecked. The release build has no overflow
// checks, so when v1 is large enough for the curve to sell more than reserve1, the
// subtraction wraps and the vault pays with the tokens reserved for player and creator.
// The curve can sell more than reserve1 before migration when
//   v1 * migration_threshold > reserve1 * v0
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  ata,
  big,
  buy,
  fetchMission,
  fundedKeypair,
  lamports,
  moderateAccounts,
  prepareMigrate,
  sell,
  send,
  sendExpectFail,
  setupProtocol,
  sol,
  tokenBalance,
  tradableMission,
} from "../helpers/index.js";

const TOKEN = 1_000_000_000n; // 9 decimals
const RESERVE1 = 985_000_000n * TOKEN; // initial reserve1: 1B minus the 1.5% payouts
const RESERVED = 15_000_000n * TOKEN;
const THRESHOLD = sol(82.2); // default migration_threshold
const fmt = (units: bigint) => `${Number(units / TOKEN) / 1e6}M`;

test("M-04: a buyer takes the tokens reserved for the player and creator (v1 = 2B)", async () => {
  const env = await setupProtocol({ v1: 2_000_000_000n * TOKEN });
  const mission = await tradableMission(env);
  const trader = fundedKeypair(env.svm);
  assert.equal(big(fetchMission(env, mission).reserve1), RESERVE1);
  assert.equal(tokenBalance(env.svm, mission.vault), RESERVE1 + RESERVED);

  const excess = 10_000_000n * TOKEN;
  await buy(env, mission, trader, RESERVE1 + excess);

  const reserve1 = big(fetchMission(env, mission).reserve1);
  const vault = tokenBalance(env.svm, mission.vault);
  console.log(`bought ${fmt(RESERVE1 + excess)} with reserve1 = ${fmt(RESERVE1)}`);
  console.log(`reserve1 after: ${reserve1} (2^64 - ${excess})`);
  console.log(`vault after:    ${fmt(vault)}, owed to player and creator: ${fmt(RESERVED)}`);
  assert.equal(tokenBalance(env.svm, ata(trader.publicKey, mission.mint)), RESERVE1 + excess);
  assert.equal(reserve1, 2n ** 64n - excess, "reserve1 wrapped");
  assert.equal(vault, RESERVED - excess);
});

test("M-04: migration is impossible after reserve1 wraps (v1 = 370M)", async () => {
  const env = await setupProtocol({ v1: 370_000_000n * TOKEN });
  const mission = await tradableMission(env);
  const trader = fundedKeypair(env.svm);

  // an ordinary purchase that reaches migration_threshold
  await buy(env, mission, trader, 1_000_000_000n * TOKEN);
  const m = fetchMission(env, mission);
  assert.deepEqual(m.tradeStatus, { migrationRequired: {} });
  assert.equal(big(m.reserve0), THRESHOLD);
  assert.ok(big(m.reserve1) > 2n ** 63n, "reserve1 wrapped");
  console.log(`\nthreshold reached: reserve0 = ${big(m.reserve0)} lamports, reserve1 = ${big(m.reserve1)}`);

  const res = sendExpectFail(env.svm, [await prepareMigrate(env, mission)], [env.executor]);
  console.log("migrate:", res.meta().logs().filter((l) => /Error|failed/.test(l)).join("\n         "));
  assert.ok(res.meta().logs().some((l) => l.includes("insufficient funds")));
  assert.ok(lamports(env.svm, mission.state) >= THRESHOLD, "the SOL stays in the mission PDA");

  // trading is closed as well, so holders cannot exit
  await assert.rejects(sell(env, mission, trader, TOKEN), /MissionxNotTradable/);

  // only way out: a moderator fails the mission, which reopens sells
  const accounts = moderateAccounts(env, mission);
  send(
    env.svm,
    [
      await env.program.methods.banActive(false).accountsStrict(accounts).instruction(),
      await env.program.methods.switchBanToFailed(false).accountsStrict(accounts).instruction(),
    ],
    [env.moderator],
  );
  await sell(env, mission, trader, TOKEN);
  console.log("sell: MissionxNotTradable until a moderator bans and fails the mission");
});

test("M-04 control: with v1 = 100M the threshold is reached and migrate succeeds", async () => {
  const env = await setupProtocol({ v1: 100_000_000n * TOKEN });
  const mission = await tradableMission(env);
  await buy(env, mission, fundedKeypair(env.svm), 900_000_000n * TOKEN);
  const reserve1 = big(fetchMission(env, mission).reserve1);
  assert.ok(reserve1 < RESERVE1);
  send(env.svm, [await prepareMigrate(env, mission)], [env.executor]);
  assert.deepEqual(fetchMission(env, mission).tradeStatus, { migrated: {} });
  assert.equal(tokenBalance(env.svm, ata(env.executor.publicKey, mission.mint)), reserve1);
  console.log(`\ncontrol: migrated, executor received ${fmt(reserve1)} tokens`);
});
