// Harness sanity check, not a finding: walks the happy path
// init -> update_moderator -> create_missionx -> moderate_initial -> accept_missionx -> buy -> sell
// and shows how the helpers are meant to be used in PoCs.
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
  fetchConfig,
  fetchMission,
  fundedKeypair,
  lamports,
  MINT_AMOUNT,
  openMission,
  acceptMission,
  sell,
  sendExpectFail,
  setupProtocol,
  tokenBalance,
} from "../helpers/index.js";

test("smoke: protocol setup, mission lifecycle and trading work in LiteSVM", async () => {
  const env = await setupProtocol();

  const config = fetchConfig(env);
  assert.equal(config.initialized, true);
  assert.ok(config.owner.equals(env.owner.publicKey));

  // create
  const mission = await createMission(env);
  let m = fetchMission(env, mission);
  assert.deepEqual(m.missionxStatus, { unverified: {} });
  assert.deepEqual(m.tradeStatus, { closed: {} });
  assert.equal(tokenBalance(env.svm, mission.vault), MINT_AMOUNT);

  // moderate + accept
  await openMission(env, mission);
  assert.deepEqual(fetchMission(env, mission).missionxStatus, { open: {} });

  const player = fundedKeypair(env.svm);
  await acceptMission(env, mission, player);
  m = fetchMission(env, mission);
  assert.deepEqual(m.missionxStatus, { accepted: {} });
  assert.deepEqual(m.tradeStatus, { open: {} });

  // buy
  const trader = fundedKeypair(env.svm);
  const amount = 1_000_000n * 1_000_000_000n; // 1M tokens
  const reserve1Before = big(m.reserve1);
  await buy(env, mission, trader, amount);
  const bought = tokenBalance(env.svm, ata(trader.publicKey, mission.mint));
  assert.ok(bought > 0n, "trader received tokens");
  assert.ok(big(fetchMission(env, mission).reserve1) < reserve1Before, "real token reserve decreased");

  // sell half back
  const solBefore = lamports(env.svm, trader.publicKey);
  await sell(env, mission, trader, bought / 2n);
  assert.ok(lamports(env.svm, trader.publicKey) > solBefore, "trader received SOL");

  // expected failure + error name helper
  const res = sendExpectFail(
    env.svm,
    [createAtaIx(trader.publicKey, trader.publicKey, mission.mint), await buyIx(env, mission, trader.publicKey, amount, 1n)],
    [trader],
  );
  assert.equal(anchorErrorName(res), "SlippageLimit");
});
