# Restarts this project's workspace only: other projects share the tmux server.
tmux -L n8s kill-session -t '=n8s-nanonities-dc65'
cd /home/v/nanonities && ./target/debug/n8s
