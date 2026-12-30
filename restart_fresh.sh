# Builds, then restarts this project's workspace.
cd "$(dirname "$(readlink -f "$0")")" && cargo build && sh ./restart.sh
