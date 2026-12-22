// M-03: switch_ban_to_failed only checks the trade status saved by ban_active
// (`old_trade_status.map_or(true, |s| s == Open)`), but ban_active saves it only
// when ban_sell = true. After ban_active(ban_sell = false) the saved status is None,
// the check passes, and switch_ban_to_failed unconditionally sets trade_status = Open.
//
// Scenario: a mission that was approved but never accepted (trade_status = Closed)
// is banned without freezing sells and then failed by the moderator. Trading of its
// token opens for the first time, on an already failed mission.
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  anchorErrorName,
  ata,
  big,
  buy,
  buyIx,
  createAtaIx,
  createMission,
  fetchMission,
  fundedKeypair,
  moderateAccounts,
  openMission,
  sell,
  send,
  sendExpectFail,
  setupProtocol,
  tokenBalance,
  type Env,
  type Mission,
  type MissionxAccount,
} from "../helpers/index.js";

/** `{ closed: {} }` -> "closed", `null` -> "None" */
const variant = (e: object | null) => (e === null ? "None" : Object.keys(e)[0]);

function logState(label: string, m: MissionxAccount) {
  console.log(
    `${label.padEnd(36)} status=${variant(m.missionxStatus)}, trade=${variant(m.tradeStatus)}, ` +
      `is_blocked=${m.isBlocked}, old_trade_status=${variant(m.oldTradeStatus)}, ` +
      `fail_ts=${m.failTs === null ? "None" : big(m.failTs)}`,
  );
}

async function banActive(env: Env, mission: Mission, banSell: boolean) {
  const ix = await env.program.methods.banActive(banSell).accountsStrict(moderateAccounts(env, mission)).instruction();
  send(env.svm, [ix], [env.moderator]);
}

async function switchBanToFailedIx(env: Env, mission: Mission, immediate: boolean) {
  return env.program.methods.switchBanToFailed(immediate).accountsStrict(moderateAccounts(env, mission)).instruction();
}

/** Approved by the moderator, but no player accepted it: trading was never opened. */
async function approvedNeverTradedMission(env: Env): Promise<Mission> {
  const mission = await createMission(env);
  await openMission(env, mission);
  return mission;
}

test("M-03: ban_active(false) + switch_ban_to_failed opens trading on a mission that was never tradable", async () => {
  const env = await setupProtocol();
  const mission = await approvedNeverTradedMission(env);
  const trader = fundedKeypair(env.svm);
  const amount = 1_000_000n * 1_000_000_000n; // 1M tokens

  let m = fetchMission(env, mission);
  logState("approved, no player:", m);
  assert.deepEqual(m.missionxStatus, { open: {} });
  assert.deepEqual(m.tradeStatus, { closed: {} });

  // precondition: the token cannot be traded
  const before = sendExpectFail(
    env.svm,
    [createAtaIx(trader.publicKey, trader.publicKey, mission.mint), await buyIx(env, mission, trader.publicKey, amount, 2n ** 64n - 1n)],
    [trader],
  );
  assert.equal(anchorErrorName(before), "MissionxNotTradable");
  console.log("buy before the ban:                  rejected with MissionxNotTradable");

  // 1. moderator bans the mission without freezing sells
  await banActive(env, mission, false);
  m = fetchMission(env, mission);
  logState("after ban_active(ban_sell=false):", m);
  assert.equal(m.isBlocked, true);
  assert.equal(m.oldTradeStatus, null, "ban_active did not save the trade status");
  assert.deepEqual(m.tradeStatus, { closed: {} });

  // 2. moderator fails the banned mission: the None check passes
  send(env.svm, [await switchBanToFailedIx(env, mission, false)], [env.moderator]);
  m = fetchMission(env, mission);
  logState("after switch_ban_to_failed(false):", m);
  assert.deepEqual(m.missionxStatus, { failed: {} });
  assert.deepEqual(m.tradeStatus, { open: {} }, "Closed was turned into Open");

  // 3. anyone can now trade the token of a failed mission
  const reserve0Before = big(m.reserve0);
  await buy(env, mission, trader, amount);
  const bought = tokenBalance(env.svm, ata(trader.publicKey, mission.mint));
  m = fetchMission(env, mission);
  console.log(
    `buy after the switch:                succeeded, trader got ${bought} token units, ` +
      `reserve0 ${reserve0Before} -> ${big(m.reserve0)} lamports`,
  );
  assert.ok(bought > 0n);
  assert.ok(big(m.reserve0) > reserve0Before);

  await sell(env, mission, trader, bought / 2n);
  console.log("sell after the switch:               succeeded");
});

test("M-03 control: with ban_sell = true the same mission is rejected by switch_ban_to_failed", async () => {
  const env = await setupProtocol();
  const mission = await approvedNeverTradedMission(env);

  await banActive(env, mission, true);
  const m = fetchMission(env, mission);
  logState("\nafter ban_active(ban_sell=true):", m);
  assert.deepEqual(m.oldTradeStatus, { closed: {} }, "the Closed status was saved");

  const res = sendExpectFail(env.svm, [await switchBanToFailedIx(env, mission, false)], [env.moderator]);
  assert.equal(anchorErrorName(res), "MissionxNotTradable");
  console.log("switch_ban_to_failed:                rejected with MissionxNotTradable (intended behaviour)");
});
