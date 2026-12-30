# Anchor 0.30.1 builds the IDL with the latest nightly by default, which no longer
# has proc_macro::SourceFile. Pin the last known good one.
export RUSTUP_TOOLCHAIN := nightly-2025-04-01

METADATA_ID := metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s
METADATA_SO := tests/fixtures/metadata.so

.PHONY: build test

build:
	anchor build

test: node_modules $(METADATA_SO)
	anchor test

node_modules: package.json yarn.lock
	yarn install --frozen-lockfile
	@touch $@

$(METADATA_SO):
	mkdir -p $(@D)
	solana program dump -u mainnet-beta $(METADATA_ID) $@
