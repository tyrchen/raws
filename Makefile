build:
	@cargo build

test:
	@cargo nextest run --all-features

release:
	@cargo release tag --execute
	@git cliff -o CHANGELOG.md
	@git commit -a -n -m "Update CHANGELOG.md" || true
	@git push origin master
	@cargo release push --execute

codegen:
	@cargo run -p raws-codegen -- --models-dir codegen/models --output-dir crates/raws-cli/src/generated --services sts,iam,ec2

codegen-all:
	@cargo run -p raws-codegen -- --models-dir codegen/models --output-dir crates/raws-cli/src/generated

update-submodule:
	@git submodule update --init --recursive --remote

.PHONY: build test release codegen codegen-all update-submodule
