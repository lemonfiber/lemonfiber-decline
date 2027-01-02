#!/usr/bin/env bash
# The address of an invitation's page holds its secret. None stands in what the image $1 writes, nor
# in any file its container or its configuration keeps: while the service holds no table, for an open
# invitation, one that can only be declined, a lapsed one and none at all, and while a record it needs
# cannot be read. Each is tried at the address links have and at the one they had, /decline/<secret>.
set -euo pipefail
image="$1"
work="$(mktemp -d)"
trap 'docker rm -f decline-log-check >/dev/null 2>&1' EXIT
at=http://127.0.0.1:18080

stands() {
  local secret="$1"
  [[ "$({ docker logs decline-log-check 2>&1; docker export decline-log-check; cat "$work"/*; } | grep -acF "$secret")" -gt 0 ]]
}

kept_out() {
  local secret="$1" password="a password typed on $1" status address
  for path in "" /password /decline /elsewhere "?key=$secret"; do
    status="$(curl -s -m 20 -o /dev/null -w '%{http_code}' -e "$at/invitation/$secret" "$at/invitation/$secret$path")"
    [[ "$status" = 200 || "$path$status" = /elsewhere404 ]] || { echo "::error::$secret$path answered $status"; exit 1; }
  done
  status="$(curl -s -m 20 -o /dev/null -w '%{http_code}' -e "$at/decline/$secret" "$at/decline/$secret?key=$secret")"
  [[ "$status" = 200 ]] || { echo "::error::/decline/$secret answered $status"; exit 1; }
  for address in "invitation/$secret/password" "invitation/$secret/decline" "decline/$secret"; do
    curl -s -m 20 -o /dev/null --data-urlencode "password=$password" --data-urlencode "again=$password" \
      "$at/$address"
  done
  head -c 9000 /dev/zero | curl -s -m 20 -o /dev/null --data-binary @- "$at/invitation/$secret/password" || true
  exec 3<>/dev/tcp/127.0.0.1/18080
  printf 'POST /invitation/%s/password HTTP/1.1\r\nHost: here\r\nContent-Length: 90\r\n\r\npass' "$secret" >&3
  exec 3>&-
  sleep 1
  if stands "$secret"; then
    echo "::error::an address stands in what the service writes or keeps"
    exit 1
  fi
}

starts() {
  docker rm -f decline-log-check >/dev/null 2>&1 || true
  docker run -d --name decline-log-check --user "$(id -u):$(id -g)" --read-only --cap-drop ALL \
    --security-opt no-new-privileges -p 127.0.0.1:18080:8080 -v "$work:/config" "$image" >/dev/null
  for _ in $(seq 1 30); do
    curl -sf -m 2 -o /dev/null "$at/health" && return 0
    sleep 1
  done
  docker logs decline-log-check
  echo "::error::the service did not start"
  exit 1
}

says() {
  local line="$1"
  docker logs decline-log-check 2>&1 | grep -cF "$line" >/dev/null \
    || { echo "::error::the service never said \"$line\", so this proves nothing"; exit 1; }
}

invitation() {
  local secret="$1" lapses="$2" sealed="$3"
  jq -n --arg token "$(printf %s "$secret" | sha256sum | cut -d' ' -f1)" --argjson lapses "$lapses" \
    --argjson sealed "$sealed" \
    '{token: $token, account: "a7f3", name: "ana", issued: 1790812800, lapses: $lapses, sealed: $sealed, code: false}'
}

touch "$work/none"
starts
kept_out "no-table-4f9a1c"

jq -n --argjson open "$(invitation open-4f9a1c 4102444800 '"opened by no secret"')" \
  --argjson refusable "$(invitation refusable-4f9a1c 4102444800 null)" \
  --argjson lapsed "$(invitation lapsed-4f9a1c 1790812801 null)" \
  '{format: 2, least: 12, invitations: [$open, $refusable, $lapsed]}' > "$work/invitations.json"
starts
curl -s "$at/invitation/open-4f9a1c" | grep -cF ana >/dev/null \
  || { echo "::error::the open invitation was not shown, so this proves nothing"; exit 1; }
for address in invitation decline; do
  shown="$(curl -s "$at/$address/refusable-4f9a1c")"
  [[ "$shown" = *"Decline the invitation"* && "$shown" != *"<input"* ]] \
    || { echo "::error::/$address/ did not offer a refusal alone, so this proves nothing"; exit 1; }
done
for secret in open-4f9a1c refusable-4f9a1c lapsed-4f9a1c unknown-4f9a1c; do kept_out "$secret"; done
says "holds no password its own secret opens"

echo '{' > "$work/claims.json"
starts
kept_out "open-4f9a1c"
says "an invitation was not answered, because claims.json could not be read"
echo "no address in what the service writes or keeps"
