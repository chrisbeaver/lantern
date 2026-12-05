.PHONY: check fmt clippy test sqlx-prepare

check: fmt clippy test

fmt:
	cargo fmt --all -- --check

clippy:
	cargo clippy --workspace --all-targets -- -D warnings

test:
	cargo test --workspace

# Regenerate offline query metadata (.sqlx/) after changing a query or migration.
sqlx-prepare:
	DATABASE_URL=sqlite:$(CURDIR)/dev/data/sqlx-prepare.db cargo sqlx database reset -y --source crates/lantern-store/migrations
	DATABASE_URL=sqlite:$(CURDIR)/dev/data/sqlx-prepare.db cargo sqlx prepare --workspace
