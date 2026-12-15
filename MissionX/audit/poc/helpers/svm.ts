// Generic LiteSVM helpers: VM setup, sending transactions, time travel, balances.
// Nothing here is MissionX-specific.
import { existsSync } from "node:fs";
import {
  Keypair,
  LAMPORTS_PER_SOL,
  PublicKey,
  Transaction,
  type TransactionInstruction,
} from "@solana/web3.js";
import { TOKEN_2022_PROGRAM_ID, unpackAccount } from "@solana/spl-token";
import { FailedTransactionMetadata, LiteSVM, type TransactionMetadata } from "litesvm";

/** Start every test at a realistic wall-clock time instead of 0. */
export const START_TIMESTAMP = 1_765_000_000n;

export function newSvm(programs: { id: PublicKey; so: string }[]): LiteSVM {
  const svm = new LiteSVM();
  for (const { id, so } of programs) {
    if (!existsSync(so)) {
      throw new Error(`${so} not found: run \`npm run build\` in audit/poc first`);
    }
    svm.addProgramFromFile(id, so);
  }
  const clock = svm.getClock();
  clock.unixTimestamp = START_TIMESTAMP;
  svm.setClock(clock);
  return svm;
}

export function sol(amount: number): bigint {
  return BigInt(Math.round(amount * LAMPORTS_PER_SOL));
}

export function fundedKeypair(svm: LiteSVM, lamports: bigint = sol(1_000)): Keypair {
  const kp = Keypair.generate();
  svm.airdrop(kp.publicKey, lamports);
  return kp;
}

function buildTx(svm: LiteSVM, ixs: TransactionInstruction[], signers: Keypair[]): Transaction {
  if (signers.length === 0) throw new Error("at least one signer (the fee payer) is required");
  const tx = new Transaction();
  tx.recentBlockhash = svm.latestBlockhash();
  tx.feePayer = signers[0].publicKey;
  tx.add(...ixs);
  tx.sign(...signers);
  return tx;
}

/** Sends a transaction that is expected to succeed; throws with the logs otherwise. */
export function send(svm: LiteSVM, ixs: TransactionInstruction[], signers: Keypair[]): TransactionMetadata {
  const res = svm.sendTransaction(buildTx(svm, ixs, signers));
  // a fresh blockhash lets identical transactions be sent again
  svm.expireBlockhash();
  if (res instanceof FailedTransactionMetadata) {
    throw new Error(`transaction failed: ${res.err()}\n${res.meta().prettyLogs()}`);
  }
  return res;
}

/** Sends a transaction that is expected to fail; throws if it succeeds. */
export function sendExpectFail(
  svm: LiteSVM,
  ixs: TransactionInstruction[],
  signers: Keypair[],
): FailedTransactionMetadata {
  const res = svm.sendTransaction(buildTx(svm, ixs, signers));
  svm.expireBlockhash();
  if (!(res instanceof FailedTransactionMetadata)) {
    throw new Error(`transaction was expected to fail but succeeded:\n${res.prettyLogs()}`);
  }
  return res;
}

/** Anchor error name from the logs of a failed transaction, e.g. "SlippageLimit". */
export function anchorErrorName(res: FailedTransactionMetadata): string | undefined {
  for (const line of res.meta().logs()) {
    const m = line.match(/Error Code: (\w+)\./);
    if (m) return m[1];
  }
  return undefined;
}

export function now(svm: LiteSVM): bigint {
  return svm.getClock().unixTimestamp;
}

/** Moves the clock forward by `seconds` (and the slot by 1 so the bank changes). */
export function advanceTime(svm: LiteSVM, seconds: bigint | number): void {
  const clock = svm.getClock();
  clock.unixTimestamp += BigInt(seconds);
  clock.slot += 1n;
  svm.setClock(clock);
  svm.expireBlockhash();
}

export function lamports(svm: LiteSVM, address: PublicKey): bigint {
  return svm.getBalance(address) ?? 0n;
}

/** Token amount of a token account, or 0 if it does not exist. */
export function tokenBalance(
  svm: LiteSVM,
  tokenAccount: PublicKey,
  tokenProgram: PublicKey = TOKEN_2022_PROGRAM_ID,
): bigint {
  const info = svm.getAccount(tokenAccount);
  if (!info) return 0n;
  return unpackAccount(tokenAccount, { ...info, data: Buffer.from(info.data) }, tokenProgram).amount;
}
