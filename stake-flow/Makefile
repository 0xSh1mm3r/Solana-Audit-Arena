build:
	# anchor build -- --tools-version v1.52
	cargo-build-sbf --tools-version v1.52
	anchor idl build -o target/idl/stake_flow.json
	anchor idl type target/idl/stake_flow.json -o target/types/stake_flow.ts
test: build
	anchor test --skip-build
