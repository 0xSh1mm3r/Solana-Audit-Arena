// M-02: create_missionx sizes the mint before adding MetadataPointer to the
// extension list, so with config.metadata_authority set every mission creation
// fails inside Token-2022 with InvalidAccountData.
import { test } from "node:test";
import assert from "node:assert/strict";
import { Keypair } from "@solana/web3.js";
import { ExtensionType, getMintLen } from "@solana/spl-token";
import {
  createMission,
  createMissionIx,
  fundedKeypair,
  sendExpectFail,
  setupProtocol,
} from "../helpers/index.js";

test("M-02: create_missionx always fails while metadata_authority is set", async () => {
  const baseLen = getMintLen([]);
  const pointerLen = getMintLen([ExtensionType.MetadataPointer]);
  console.log(`mint size without extensions      : ${baseLen} bytes (what create_missionx allocates)`);
  console.log(`mint size with MetadataPointer    : ${pointerLen} bytes (what Token-2022 needs)`);

  const env = await setupProtocol({ metadataAuthority: Keypair.generate().publicKey });

  const creator = fundedKeypair(env.svm);
  const mint = Keypair.generate();
  const res = sendExpectFail(
    env.svm,
    [await createMissionIx(env, creator.publicKey, mint.publicKey)],
    [creator, mint],
  );
  const logs = res.meta().logs();
  console.log("\n--- create_missionx logs (metadata_authority set)");
  for (const line of logs) console.log(line);

  const ptrInit = logs.findIndex((l) => l.includes("MetadataPointerInstruction::Initialize"));
  assert.ok(ptrInit >= 0, "the failing CPI is MetadataPointer::Initialize");
  assert.ok(
    logs.slice(ptrInit).some((l) => l.includes("InvalidAccountData") || l.includes("invalid account data")),
    "Token-2022 rejects the 82-byte mint with InvalidAccountData",
  );
  assert.equal(env.svm.getAccount(mint.publicKey), null, "the whole transaction was rolled back");
});

test("M-02 control: the same creation succeeds when metadata_authority is None", async () => {
  const env = await setupProtocol({ metadataAuthority: null });
  const mission = await createMission(env);
  const mintAccount = env.svm.getAccount(mission.mint);
  assert.ok(mintAccount, "mint exists");
  assert.equal(mintAccount.data.length, getMintLen([]), "mint allocated without extension space");
  console.log(`\ncontrol: mission created, mint size ${mintAccount.data.length} bytes`);
});
