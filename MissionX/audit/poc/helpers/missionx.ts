// MissionX-specific helpers: program client, PDAs, account decoding and the
// common protocol flows (init -> create -> moderate -> accept -> trade).
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
// @coral-xyz/anchor 0.30 is CommonJS: named ESM imports fail at runtime
import anchor, { type Provider } from "@coral-xyz/anchor";
const { BN, BorshCoder, EventParser, Program } = anchor;
type BN = InstanceType<typeof BN>;
type Program<T extends anchor.Idl> = anchor.Program<T>;
import {
  Connection,
  Keypair,
  PublicKey,
  SystemProgram,
  SYSVAR_RENT_PUBKEY,
  type TransactionInstruction,
} from "@solana/web3.js";
import {
  createAssociatedTokenAccountIdempotentInstruction,
  getAssociatedTokenAddressSync,
  TOKEN_2022_PROGRAM_ID,
} from "@solana/spl-token";
import type { LiteSVM, TransactionMetadata } from "litesvm";
import type { MissionxTokens } from "../idl/missionx_tokens.js";
import { fundedKeypair, lamports, newSvm, send, sol, tokenBalance } from "./svm.js";

const IDL_PATH = fileURLToPath(new URL("../idl/missionx_tokens.json", import.meta.url));
const SO_PATH = fileURLToPath(new URL("../../../target/deploy/missionx_tokens.so", import.meta.url));

export const IDL = JSON.parse(readFileSync(IDL_PATH, "utf8")) as MissionxTokens;
export const PROGRAM_ID = new PublicKey(IDL.address);
export const TOKEN_PROGRAM = TOKEN_2022_PROGRAM_ID;

// Mirrors src/constants.rs
export const MINT_AMOUNT = 1_000_000_000n * 1_000_000_000n;
export const BPS = 10_000n;
export const OPEN_DURATION_MIN = 60n * 60n;
export const OPEN_DURATION_MAX = 48n * 60n * 60n;

const SEED_CONFIG = Buffer.from("MISSIONX.CONFIG");
const SEED_TOKEN_VAULT = Buffer.from("MISSIONX.TOKEN_VAULT");
const SEED_STATE = Buffer.from("MISSIONX.STATE");
const SEED_MODERATOR = Buffer.from("MISSIONX.MODERATOR");

// ---------------------------------------------------------------- PDAs

export function configPda(): PublicKey {
  return PublicKey.findProgramAddressSync([SEED_CONFIG], PROGRAM_ID)[0];
}

export function missionxStatePda(mint: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([SEED_STATE, mint.toBuffer()], PROGRAM_ID)[0];
}

export function tokenVaultPda(mint: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync(
    [SEED_TOKEN_VAULT, mint.toBuffer(), missionxStatePda(mint).toBuffer()],
    PROGRAM_ID,
  )[0];
}

export function moderatorPda(moderator: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync([SEED_MODERATOR, moderator.toBuffer()], PROGRAM_ID)[0];
}

export function ata(owner: PublicKey, mint: PublicKey): PublicKey {
  return getAssociatedTokenAddressSync(mint, owner, true, TOKEN_PROGRAM);
}

export function createAtaIx(payer: PublicKey, owner: PublicKey, mint: PublicKey): TransactionInstruction {
  return createAssociatedTokenAccountIdempotentInstruction(payer, ata(owner, mint), owner, mint, TOKEN_PROGRAM);
}

// ---------------------------------------------------------------- client

/**
 * Anchor client used only to build instructions and (de)serialize data.
 * Transactions go to LiteSVM through `send`, never to the dummy RPC below.
 */
export function newProgram(): Program<MissionxTokens> {
  const provider = { connection: new Connection("http://127.0.0.1:1") } as unknown as Provider;
  return new Program<MissionxTokens>(IDL, provider);
}

export type ConfigAccount = Awaited<ReturnType<Program<MissionxTokens>["account"]["configuration"]["fetch"]>>;
export type MissionxAccount = Awaited<ReturnType<Program<MissionxTokens>["account"]["missionx"]["fetch"]>>;

function decode<T>(svm: LiteSVM, program: Program<MissionxTokens>, name: string, address: PublicKey): T {
  const info = svm.getAccount(address);
  if (!info) throw new Error(`account ${address.toBase58()} (${name}) does not exist`);
  return program.coder.accounts.decode(name, Buffer.from(info.data)) as T;
}

/** Events emitted by a successful transaction, as `{ name, data }`. */
export function parseEvents(program: Program<MissionxTokens>, res: TransactionMetadata) {
  const parser = new EventParser(PROGRAM_ID, new BorshCoder(IDL));
  return [...parser.parseLogs(res.logs())];
}

// ---------------------------------------------------------------- protocol setup

export interface ProtocolParams {
  isEnabled: boolean;
  payoutMin: bigint;
  payoutMax: bigint;
  creationFee: bigint;
  /** Virtual SOL reserve of the bonding curve. Chosen for the PoCs, not taken from the project. */
  v0: bigint;
  /** Virtual token reserve of the bonding curve. Chosen for the PoCs, not taken from the project. */
  v1: bigint;
  metadataAuthority: PublicKey | null;
}

export const DEFAULT_PARAMS: ProtocolParams = {
  isEnabled: true,
  payoutMin: sol(0.1),
  payoutMax: sol(100),
  creationFee: sol(0.01),
  v0: sol(30),
  v1: 100_000_000n * 1_000_000_000n,
  metadataAuthority: null,
};

export interface Env {
  svm: LiteSVM;
  program: Program<MissionxTokens>;
  /** config.owner */
  owner: Keypair;
  /** config.fee_recipient; a funded system account */
  feeRecipient: Keypair;
  /** config.executor */
  executor: Keypair;
  /** an enabled moderator */
  moderator: Keypair;
  config: PublicKey;
  params: ProtocolParams;
}

/** Fresh VM with MissionX deployed, initialized and one enabled moderator. */
export async function setupProtocol(overrides: Partial<ProtocolParams> = {}): Promise<Env> {
  const params = { ...DEFAULT_PARAMS, ...overrides };
  const svm = newSvm([{ id: PROGRAM_ID, so: SO_PATH }]);
  const program = newProgram();
  const env: Env = {
    svm,
    program,
    owner: fundedKeypair(svm),
    feeRecipient: fundedKeypair(svm, sol(1)),
    executor: fundedKeypair(svm),
    moderator: fundedKeypair(svm),
    config: configPda(),
    params,
  };

  const initIx = await program.methods
    .init(
      params.isEnabled,
      new BN(params.payoutMin.toString()),
      new BN(params.payoutMax.toString()),
      new BN(params.creationFee.toString()),
      env.feeRecipient.publicKey,
      TOKEN_PROGRAM,
      new BN(params.v0.toString()),
      new BN(params.v1.toString()),
      params.metadataAuthority,
      env.executor.publicKey,
      Array(65).fill(0),
    )
    .accountsStrict({ config: env.config, owner: env.owner.publicKey, systemProgram: SystemProgram.programId })
    .instruction();
  send(svm, [initIx], [env.owner]);

  await setModerator(env, env.moderator.publicKey, true);
  return env;
}

export async function setModerator(env: Env, moderator: PublicKey, enabled: boolean): Promise<void> {
  const ix = await env.program.methods
    .updateModerator(enabled)
    .accountsStrict({
      owner: env.owner.publicKey,
      moderator,
      config: env.config,
      moderatorConfig: moderatorPda(moderator),
      systemProgram: SystemProgram.programId,
    })
    .instruction();
  send(env.svm, [ix], [env.owner]);
}

export function fetchConfig(env: Env): ConfigAccount {
  return decode(env.svm, env.program, "configuration", env.config);
}

// ---------------------------------------------------------------- missions

export interface Mission {
  mint: PublicKey;
  state: PublicKey;
  vault: PublicKey;
  creator: Keypair;
}

export function fetchMission(env: Env, mission: Mission | PublicKey): MissionxAccount {
  const state = mission instanceof PublicKey ? missionxStatePda(mission) : mission.state;
  return decode(env.svm, env.program, "missionx", state);
}

export async function createMissionIx(
  env: Env,
  creator: PublicKey,
  mint: PublicKey,
  opts: { payout?: bigint; openDuration?: bigint } = {},
): Promise<TransactionInstruction> {
  return env.program.methods
    .createMissionx(
      Array(65).fill(1),
      new BN((opts.payout ?? sol(1)).toString()),
      new BN((opts.openDuration ?? OPEN_DURATION_MIN).toString()),
    )
    .accountsStrict({
      user: creator,
      config: env.config,
      missionxState: missionxStatePda(mint),
      feeRecipient: env.feeRecipient.publicKey,
      tokenMint: mint,
      tokenProgram: TOKEN_PROGRAM,
      tokenVaultPda: tokenVaultPda(mint),
      systemProgram: SystemProgram.programId,
      rent: SYSVAR_RENT_PUBKEY,
    })
    .instruction();
}

export async function createMission(
  env: Env,
  opts: { creator?: Keypair; payout?: bigint; openDuration?: bigint } = {},
): Promise<Mission> {
  const creator = opts.creator ?? fundedKeypair(env.svm);
  const mint = Keypair.generate();
  send(env.svm, [await createMissionIx(env, creator.publicKey, mint.publicKey, opts)], [creator, mint]);
  return {
    mint: mint.publicKey,
    state: missionxStatePda(mint.publicKey),
    vault: tokenVaultPda(mint.publicKey),
    creator,
  };
}

/** Accounts shared by moderate_initial / ban_active / unban_active / switch_ban_to_failed. */
export function moderateAccounts(env: Env, mission: Mission, moderator: PublicKey = env.moderator.publicKey) {
  return {
    moderator,
    config: env.config,
    missionxState: mission.state,
    feeRecipient: env.feeRecipient.publicKey,
    missionxCreator: mission.creator.publicKey,
    moderatorConfig: moderatorPda(moderator),
    tokenMint: mission.mint,
    systemProgram: SystemProgram.programId,
  };
}

/** moderate_initial(block = false): Unverified -> Open. */
export async function openMission(env: Env, mission: Mission): Promise<void> {
  const ix = await env.program.methods.moderateInitial(false).accountsStrict(moderateAccounts(env, mission)).instruction();
  send(env.svm, [ix], [env.moderator]);
}

/** accept_missionx: Open -> Accepted, trading opens. */
export async function acceptMission(env: Env, mission: Mission, player: Keypair): Promise<void> {
  const ix = await env.program.methods
    .acceptMissionx()
    .accountsStrict({
      player: player.publicKey,
      config: env.config,
      missionxState: mission.state,
      missionxCreator: mission.creator.publicKey,
      tokenMint: mission.mint,
      systemProgram: SystemProgram.programId,
    })
    .instruction();
  send(env.svm, [ix], [player]);
}

/** Creates a mission, opens it and has a fresh player accept it, so it is tradable. */
export async function tradableMission(
  env: Env,
  opts: { creator?: Keypair; payout?: bigint; openDuration?: bigint } = {},
): Promise<Mission & { player: Keypair }> {
  const mission = await createMission(env, opts);
  await openMission(env, mission);
  const player = fundedKeypair(env.svm);
  await acceptMission(env, mission, player);
  return { ...mission, player };
}

// ---------------------------------------------------------------- trading

export async function buyIx(
  env: Env,
  mission: Mission,
  user: PublicKey,
  buyAmount: bigint,
  payCap: bigint,
): Promise<TransactionInstruction> {
  return env.program.methods
    .buy(new BN(buyAmount.toString()), new BN(payCap.toString()))
    .accountsStrict({
      user,
      config: env.config,
      missionxState: mission.state,
      feeRecipient: env.feeRecipient.publicKey,
      tokenMint: mission.mint,
      tokenProgram: TOKEN_PROGRAM,
      tokenVaultPda: mission.vault,
      userAta: ata(user, mission.mint),
      systemProgram: SystemProgram.programId,
    })
    .instruction();
}

export async function sellIx(
  env: Env,
  mission: Mission,
  user: PublicKey,
  sellAmount: bigint,
  minOut: bigint,
): Promise<TransactionInstruction> {
  return env.program.methods
    .sell(new BN(sellAmount.toString()), new BN(minOut.toString()))
    .accountsStrict({
      user,
      config: env.config,
      missionxState: mission.state,
      feeRecipient: env.feeRecipient.publicKey,
      tokenMint: mission.mint,
      tokenProgram: TOKEN_PROGRAM,
      tokenVaultPda: mission.vault,
      userAta: ata(user, mission.mint),
    })
    .instruction();
}

/** Buys `amount` tokens (creating the buyer's ATA if needed) with an unlimited pay cap. */
export async function buy(
  env: Env,
  mission: Mission,
  user: Keypair,
  amount: bigint,
  payCap: bigint = 2n ** 64n - 1n,
): Promise<TransactionMetadata> {
  return send(
    env.svm,
    [createAtaIx(user.publicKey, user.publicKey, mission.mint), await buyIx(env, mission, user.publicKey, amount, payCap)],
    [user],
  );
}

export async function sell(
  env: Env,
  mission: Mission,
  user: Keypair,
  amount: bigint,
  minOut: bigint = 0n,
): Promise<TransactionMetadata> {
  return send(env.svm, [await sellIx(env, mission, user.publicKey, amount, minOut)], [user]);
}

/** A funded trader whose ATA already exists, so balance diffs contain no ATA rent. */
export function newTrader(env: Env, mint: PublicKey): Keypair {
  const trader = fundedKeypair(env.svm);
  send(env.svm, [createAtaIx(trader.publicKey, trader.publicKey, mint)], [trader]);
  return trader;
}

/** State, reserves and balances relevant to a trade. */
export function snapshot(env: Env, mission: Mission, trader: Keypair) {
  const state = fetchMission(env, mission);
  return {
    state,
    reserve0: big(state.reserve0),
    reserve1: big(state.reserve1),
    traderSol: lamports(env.svm, trader.publicKey),
    traderTokens: tokenBalance(env.svm, ata(trader.publicKey, mission.mint)),
    missionSol: lamports(env.svm, mission.state),
    vaultTokens: tokenBalance(env.svm, mission.vault),
    feeSol: lamports(env.svm, env.feeRecipient.publicKey),
  };
}

/** Creates the ATAs migrate needs and returns the instruction. */
export async function prepareMigrate(env: Env, mission: Mission & { player: Keypair }) {
  const executor = env.executor.publicKey;
  const owners = [executor, mission.creator.publicKey, mission.player.publicKey, env.feeRecipient.publicKey];
  send(env.svm, owners.map((o) => createAtaIx(executor, o, mission.mint)), [env.executor]);
  return env.program.methods
    .migrate()
    .accountsStrict({
      executor,
      config: env.config,
      missionxState: mission.state,
      feeRecipient: env.feeRecipient.publicKey,
      player: mission.player.publicKey,
      tokenMint: mission.mint,
      tokenProgram: TOKEN_PROGRAM,
      tokenVaultPda: mission.vault,
      executorAta: ata(executor, mission.mint),
      creatorAta: ata(mission.creator.publicKey, mission.mint),
      playerAta: ata(mission.player.publicKey, mission.mint),
      feeRecipientAta: ata(env.feeRecipient.publicKey, mission.mint),
    })
    .instruction();
}

// ---------------------------------------------------------------- bonding curve (mirrors src/utils.rs)

export function getAmountOut(amountIn: bigint, reserveIn: bigint, reserveOut: bigint): bigint {
  return (amountIn * reserveOut) / (amountIn + reserveIn);
}

export function getAmountIn(amountOut: bigint, reserveIn: bigint, reserveOut: bigint): bigint {
  return (amountOut * reserveIn) / (reserveOut - amountOut) + 1n;
}

export function fullSolReserve(m: MissionxAccount): bigint {
  return big(m.v0) + big(m.reserve0);
}

export function fullTokenReserve(m: MissionxAccount): bigint {
  return big(m.v1) + big(m.reserve1);
}

/**
 * Converts an anchor BN (u64/i64 field) to bigint.
 * Goes through hex on purpose: the bn.js copy used by the account coder prints
 * some values wrongly in base 10 (e.g. 984e15 -> "984000000000000NaN").
 */
export function big(n: BN): bigint {
  return n.isNeg() ? -BigInt("0x" + n.abs().toString(16)) : BigInt("0x" + n.toString(16));
}
