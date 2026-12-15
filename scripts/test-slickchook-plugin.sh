#!/usr/bin/env bash
# Runs on: the development machine, as an ordinary user. Needs no root,
# Docker or systemd, so it never touches a real installation.
# Exercises scripts/slickchook-plugin without root, Docker or systemd: runs a
# copy of it with its system paths moved under a temporary directory and
# docker/systemctl/journalctl/chown/install replaced by stubs. The stub
# service "starts" by loading the plugin tree with the real binary's
# --check-plugins (what the service does at startup), so install, rollback
# and restart handling run against the real plugin loader.
#
# Usage: scripts/test-slickchook-plugin.sh   (builds the debug binary first)
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
cargo build --quiet --manifest-path "${ROOT}/Cargo.toml" --bin slickchook
BIN="${ROOT}/target/debug/slickchook"
T=$(mktemp -d)
trap 'rm -rf -- "${T}"' EXIT
mkdir -p "${T}"/{stubs,bundled,etc,lock,state/images} "${T}/varlib/plugins"
: >"${T}/state/journal"
echo inactive >"${T}/state/active"
echo 0 >"${T}/state/starts"

sed -e "s|/var/lib/slickchook|${T}/varlib|g" \
    -e "s|/usr/share/slickchook/plugins|${T}/bundled|g" \
    -e "s|/etc/slickchook|${T}/etc|g" \
    -e "s|/var/log/slickchook-plugin|${T}/log|g" \
    -e "s|/var/backups/slickchook/plugin-packages|${T}/backups|g" \
    -e "s|/run/lock/slickchook-plugin.lock|${T}/lock/plugin.lock|g" \
    -e "s|/opt/slickchook/slickchook|${BIN}|g" \
    -e 's|^\[\[ \${EUID} -eq 0 \]\] .*|true|' \
    -e 's|^getent group .*|true|' \
    "${ROOT}/scripts/slickchook-plugin" >"${T}/slickchook-plugin"
chmod +x "${T}/slickchook-plugin"

# --- stubs ---------------------------------------------------------------
cat >"${T}/stubs/docker" <<EOF
#!/usr/bin/env bash
# Images are files under state/images (name with / and : escaped).
img() { printf '%s/state/images/%s' "${T}" "\$(printf '%s' "\$1" | tr '/:' '__')"; }
case "\$1 \${2:-}" in
  "image inspect") [[ -f \$(img "\$3") ]] ;;
  "image rm") rm -f "\$(img "\$3")" ;;
  "tag "*) cp "\$(img "\$2")" "\$(img "\$3")" ;;
  "pull "*) echo "pulled \$2" >"\$(img "\$2")" ;;
  "build "*)
    tag="" context=""
    shift
    while ((\$#)); do
      case \$1 in --tag) tag=\$2; shift ;; --*) ;; *) context=\$1 ;; esac
      shift
    done
    if [[ -f \${context}/BUILD_FAILS ]]; then echo "stub build failure" >&2; exit 1; fi
    cat "\${context}"/*.toml "\${context}/Dockerfile" >"\$(img "\${tag}")"
    ;;
  *) echo "docker stub: unsupported: \$*" >&2; exit 1 ;;
esac
EOF

cat >"${T}/stubs/systemctl" <<EOF
#!/usr/bin/env bash
S=${T}/state
start() {
  echo \$((\$(cat \$S/starts) + 1)) >\$S/starts
  # Startup fails if the real loader rejects the tree, or if a plugin
  # directory holds BREAKS_STARTUP (a failure the pre-check can't see).
  if ! out=\$("${BIN}" --check-plugins "${T}/varlib/plugins" 2>&1) \
      || find "${T}/varlib/plugins" -name BREAKS_STARTUP | grep -q .; then
    echo "Error: startup failed \${out}" >>\$S/journal
    echo failed >\$S/active
    return 1
  fi
  echo "MCP Streamable HTTP server running at http://127.0.0.1:8080/mcp" >>\$S/journal
  echo active >\$S/active
}
case \$1 in
  cat) exit 0 ;;
  stop) echo inactive >\$S/active ;;
  start|restart) start || true ;;
  is-active) [[ \$(cat \$S/active) == active ]] ;;
  show)
    case \$4 in
      ActiveState) cat \$S/active ;;
      NRestarts) echo 0 ;;
    esac
    ;;
  *) echo "systemctl stub: unsupported: \$*" >&2; exit 1 ;;
esac
EOF

cat >"${T}/stubs/journalctl" <<EOF
#!/usr/bin/env bash
# Cursor = number of journal lines so far.
J=${T}/state/journal
if [[ " \$* " == *" --show-cursor "* ]]; then echo "-- cursor: \$(wc -l <\$J)"; exit 0; fi
after=0
while ((\$#)); do [[ \$1 == --after-cursor ]] && after=\$2; shift; done
tail -n +\$((after + 1)) \$J
EOF

printf '#!/usr/bin/env bash\nexit 0\n' >"${T}/stubs/chown"
cat >"${T}/stubs/install" <<'EOF'
#!/usr/bin/env bash
args=()
while (($#)); do
  case $1 in -o|-g) shift ;; *) args+=("$1") ;; esac
  shift
done
exec /usr/bin/install "${args[@]}"
EOF
chmod +x "${T}"/stubs/*

# --- helpers -------------------------------------------------------------
PASS=0
FAIL=0
run() {  # run <args...>: sets OUT and RC
  set +e
  OUT=$(PATH="${T}/stubs:${PATH}" "${T}/slickchook-plugin" "$@" 2>&1)
  RC=$?
  set -e
}
check() {  # check <description> <condition...>
  local description=$1
  shift
  if "$@"; then
    PASS=$((PASS + 1))
  else
    FAIL=$((FAIL + 1))
    echo "FAIL: ${description}"
    echo "${OUT}" | sed 's/^/    | /'
  fi
}
has() {  # has <pattern>...: OUT matches every pattern
  local pattern
  for pattern in "$@"; do
    grep -Eq -- "${pattern}" <<<"${OUT}" || return 1
  done
}
starts() { cat "${T}/state/starts"; }
live() {  # live <plugin>...: every plugin is installed
  local name
  for name in "$@"; do
    [[ -d ${T}/varlib/plugins/${name} ]] || return 1
  done
}
image() { [[ -f ${T}/state/images/$(printf '%s' "$1" | tr '/:' '__') ]]; }
plugin() {  # plugin <dir> <name> [manifest-name] [local|upstream] [extra toml]
  local dir=${T}/bundled/$1 name=$2 manifest_name=${3:-$2} kind=${4:-local}
  mkdir -p "${dir}"
  if [[ ${kind} == local ]]; then
    printf 'FROM scratch\n' >"${dir}/Dockerfile"
    container="slickchook-plugin/${name}:local"
  else
    container="upstream/${name}:1.0"
  fi
  printf 'name = "%s"\ncontainer = "%s"\ndescription = "Test plugin %s."\n%s' \
    "${manifest_name}" "${container}" "${name}" "${5:-}" >"${dir}/${name}.toml"
}

# --- scenarios -----------------------------------------------------------
plugin alpha alpha
plugin beta beta
plugin gamma gamma gamma upstream
plugin example example
plugin vt vt vt local $'[[secrets]]\nenv_var = "VT_API_KEY"\ndescription = "Key."\nrequired = true\n'

run install-many --dry-run alpha beta gamma
check "dry run reports the plan" has 'would-new +alpha +build slickchook-plugin/alpha:local'
check "dry run plans a pull for a missing upstream image" has 'would-new +gamma +pull upstream/gamma:1.0'
check "dry run changes nothing" bash -c "[[ $(starts) == 0 ]] && ! [[ -d ${T}/varlib/plugins/alpha ]]"

run install-many alpha beta gamma
check "install-many succeeds" [ "${RC}" -eq 0 ]
check "installs all three" has 'installed +alpha' 'installed +beta' 'installed +gamma'
check "with exactly one service start" [ "$(starts)" -eq 1 ]
check "pulls the missing upstream image" image upstream/gamma:1.0
check "plugins are live" live alpha beta gamma

run install-many alpha beta gamma
check "a rerun skips unchanged plugins" has 'unchanged +alpha' 'unchanged +gamma'
check "without restarting the service" [ "$(starts)" -eq 1 ]

printf 'name = "delta"\nthis is not toml\n' >"${T}/bundled/alpha/alpha.toml.bak"
rm "${T}/bundled/alpha/alpha.toml.bak"
echo '# changed' >>"${T}/bundled/beta/beta.toml"
plugin dup dup alpha              # declares the name of installed alpha
plugin broken broken
printf 'name = "broken"\nthis is not toml\n' >"${T}/bundled/broken/broken.toml"
plugin badbuild badbuild
touch "${T}/bundled/badbuild/BUILD_FAILS"
run install-many beta dup broken badbuild
check "fails overall when a plugin fails" [ "${RC}" -eq 1 ]
check "updates the changed plugin" has 'updated +beta +previous package:'
check "rejects a duplicate plugin name before touching the service" has 'failed +dup +.*would stop the service from starting'
check "rejects an invalid manifest" has 'failed +broken +invalid manifest: '
check "reports a failed build with its reason and log" has 'failed +badbuild +stub build failure \(log: '
check "still one restart for the batch" [ "$(starts)" -eq 2 ]
check "a rejected plugin is not live" bash -c "! [[ -d ${T}/varlib/plugins/dup || -d ${T}/varlib/plugins/broken || -d ${T}/varlib/plugins/badbuild ]]"
check "no stage or check directories are left behind" bash -c "! ls -A ${T}/varlib | grep -q '^\.plugin-'"

old_beta_image=$(cat "${T}/state/images/slickchook-plugin_beta_local")
echo '# breaks startup' >>"${T}/bundled/beta/beta.toml"
touch "${T}/bundled/beta/BREAKS_STARTUP"
plugin epsilon epsilon
run install-many beta epsilon
check "isolates a plugin that breaks startup" has 'failed +beta +the service did not start with it' 'installed +epsilon'
check "keeps the good plugin and restarts once per plugin while isolating" [ "$(starts)" -eq 5 ]
check "restores the previous version of the broken plugin" bash -c "! [[ -f ${T}/varlib/plugins/beta/BREAKS_STARTUP ]]"
check "restores its previous image" [ "$(cat "${T}/state/images/slickchook-plugin_beta_local")" == "${old_beta_image}" ]
check "keeps the rejected package for inspection" bash -c "ls ${T}/backups | grep -q '^beta-.*\.failed$'"
check "leaves the service running" [ "$(cat "${T}/state/active")" == active ]
rm "${T}/bundled/beta/BREAKS_STARTUP"

printf 'name = "zeta"\nthis is not toml\n' >"${T}/zeta.toml"
mkdir -p "${T}/pkg/zeta"
mv "${T}/zeta.toml" "${T}/pkg/zeta/zeta.toml"
before=$(starts)
run install "${T}/pkg/zeta"
check "install rejects a plugin that would stop startup" [ "${RC}" -ne 0 ]
check "without restarting the service" [ "$(starts)" -eq "${before}" ]
check "and says nothing was changed" has 'nothing was changed'

run install "${T}/bundled/vt"
check "single install still works" has 'Installed plugin vt\.'
run install-many vt
check "warns about a missing required secret" has 'vt: required secret VT_API_KEY is not set'
echo 'VT_API_KEY=abc123' >"${T}/etc/plugin-secrets.env"
run install-many vt
check "no warning once the secret is set" bash -c "! grep -q 'required secret' <<<\"\${0}\"" "${OUT}"

printf '# core set\nalpha\n\n  gamma  # upstream\nalpha\n' >"${T}/list"
run install-many --list "${T}/list"
check "--list reads names, ignoring comments, blanks and duplicates" has 'Summary \(2 plugin' 'unchanged +alpha' 'unchanged +gamma'

run install-many --all --dry-run
check "--all skips the example template" bash -c "! grep -q ' example ' <<<\"\${0}\"" "${OUT}"
check "--all includes the bundled plugins" has 'alpha' 'epsilon'

run remove epsilon
check "remove still works" has 'Removed plugin epsilon\.'

echo
echo "slickchook-plugin tests: ${PASS} passed, ${FAIL} failed"
((FAIL == 0))
