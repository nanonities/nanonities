# Restarts this project's workspace only: other projects share the tmux server.
cd "$(dirname "$(readlink -f "$0")")" || exit 1
# Found by its folder: the session's name has a hash of the project's path.
tmux -L n8s list-sessions -F '#{session_name} #{session_path}' 2>/dev/null |
  while read -r name path; do
    [ "$path" != "$PWD" ] || tmux -L n8s kill-session -t "=$name"
  done
./target/debug/n8s
