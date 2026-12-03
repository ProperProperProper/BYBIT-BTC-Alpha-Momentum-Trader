#!/bin/zsh
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
exec cargo run --manifest-path "$ROOT/Cargo.toml" -p tr-data --bin qfex_symbols -- "$@"
