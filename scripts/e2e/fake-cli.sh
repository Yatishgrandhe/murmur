#!/bin/bash
# Stand-in for `claude` and `codex` in the Prompt Mode research tests (scripts/e2e/research.py links it
# under both names). It writes a plain prompt for the rewrite call and misbehaves as asked in the
# research call, so Murmur's handling of a failing, hanging, slow or noisy search can be checked
# without a network or a sign-in.
#   FAKE_DIR       folder for its counter and log (required)
#   FAKE_RESEARCH  one mode per research call, comma separated, the last one repeats:
#                  ok fail exit1 hang slow garbage noresult nosearch none huge hugeline
#   FAKE_SECS      how long `ok` takes before it answers (default 3)
#   FAKE_SLOW      how long `slow` takes (default 75)
name=$(basename "$0")
D=${FAKE_DIR:?}
args="$*"
now() { date +%s; }
case "$name:$args" in
  claude:*WebSearch* | codex:*'web_search="live"'*) research=1 ;;
  *) research=0 ;;
esac
if [ "$research" = 0 ]; then
  case "$args" in
    "auth status"*) echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit 0 ;;
    "login status"*) echo 'Logged in using ChatGPT'; exit 0 ;;
    "features list"*) exit 0 ;;
  esac
  cat > /dev/null
  text='## Goal\nFake prompt written by the test.'
  if [ "$name" = codex ]; then
    out=$(echo "$args" | sed -n 's/.* -o \([^ ]*\).*/\1/p')
    [ -n "$out" ] && printf "$text" > "$out"
    printf '{"type":"item.completed","item":{"type":"agent_message","text":"%s"}}\n{"type":"turn.completed"}\n' "$text"
  else
    printf '{"type":"result","is_error":false,"result":"%s"}\n' "$text"
  fi
  exit 0
fi

# ---- the research call ----
n=$(( $(cat "$D/n" 2>/dev/null || echo 0) + 1 )); echo $n > "$D/n"
mode=$(echo "$FAKE_RESEARCH" | cut -d, -f"$n"); [ -n "$mode" ] || mode=$(echo "$FAKE_RESEARCH" | awk -F, '{print $NF}')
echo "$(now) start $n $mode pid $$" >> "$D/log"
trap 'echo "$(now) killed $n" >> "$D/log"' TERM
cat > /dev/null &   # the message (the real CLI reads it too)
link='https://example.org/doc'
searched() {
  if [ "$name" = codex ]; then
    printf '{"type":"item.completed","item":{"type":"web_search","results":[{"url":"%s"}]}}\n' "$link"
  else
    printf '{"type":"user","message":{"content":[{"type":"tool_result","content":"Links: [{\\"title\\":\\"Doc\\",\\"url\\":\\"%s\\"}]"}]}}\n' "$link"
  fi
}
answer() { # $1: the text
  if [ "$name" = codex ]; then
    printf '{"type":"item.completed","item":{"type":"agent_message","text":"%s"}}\n{"type":"turn.completed"}\n' "$1"
  else
    printf '{"type":"result","is_error":false,"result":"%s"}\n' "$1"
  fi
}
case "$mode" in
  ok) sleep "${FAKE_SECS:-3}"; searched; answer "- Finding number $n from the fake search (2026) $link" ;;
  none) sleep 1; searched; answer NONE ;;
  fail) sleep 1; echo '{"type":"result","is_error":true,"result":"boom"}'; echo '{"type":"turn.failed"}'; exit 1 ;;
  exit1) echo "something went wrong" >&2; exit 1 ;;
  noresult) searched; exit 0 ;;
  nosearch) answer "- From memory only, trust me $link" ;;
  garbage) head -c 300000 /dev/urandom; echo; echo 'not json at all'; echo '{"type":'; sleep 2; searched; answer "- Finding number $n after garbage (2026) $link" ;;
  hang) sleep 31337 & wait ;;                 # a child that would outlive a plain kill of this script
  slow) sleep "${FAKE_SLOW:-75}"; searched; answer "- Finding number $n came late (2026) $link" ;;
  huge) yes '{"type":"system","pad":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}' ;;
  hugeline) yes aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | tr -d '\n' ;;
esac
echo "$(now) end $n" >> "$D/log"
