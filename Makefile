.DEFAULT_GOAL := help

APP := target/Automations.app
APP_DEV := target/Automations Dev.app

.PHONY: help run check test driver app app.debug dmg clean

help: ## List the targets
	@awk 'BEGIN {FS = ":.*## "} /^[a-zA-Z_.-]+:.*## / {printf "  make %-12s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

run: ## Run the app from source
	./scripts/build-clean-mic-driver.sh target >/dev/null
	cargo run

check: ## Type-check without building
	cargo check

test: ## Run the tests
	cargo test
	./scripts/test-clean-mic-driver.sh

driver: ## Build AutomationsCleanMic.driver
	./scripts/build-clean-mic-driver.sh target

build: ## Production build → target/Automations.app
	./scripts/bundle-macos.sh

build.debug: ## Development build → target/Automations Dev.app
	./scripts/bundle-macos.sh --debug

dmg: build ## Release build and installer → target/Automations-<version>.dmg
	./scripts/build-dmg.sh

clean: ## Remove build output
	cargo clean
