# SPDX-License-Identifier: GPL-3.0-or-later
# Volant's runtime in the WSL distribution of a Windows controller, run as
# `sh -c <this file> volant <operation> <arguments>`. It does what install.rs, fetch.rs and pack.rs
# do on Linux, with the same downloads, hash checks, lock and move into place. A line for the
# operator starts with `volant-say: `; a failure is the rest of standard error and status 3.
set -u
umask 022
fail() { printf '%s\n' "$*" >&2; exit 3; }
say() { printf 'volant-say: %s\n' "$*" >&2; }
op=$1
shift

root() { printf '%s/volant/runtime' "${XDG_DATA_HOME:-$HOME/.local/share}"; }
installed() { [ -f "$1/RUNTIME.json" ] && [ -f "$1/python/bin/python3" ]; }

# The install lock: a file holding the pid of this shell, linked into place whole so a reader
# never sees it empty. A lock whose process is gone is taken over.
lock() {
    L=$R/.$ID.lock
    t=$(mktemp "$L.XXXXXX") || fail "mktemp could not create a file in $R: check the free disk space and the permissions"
    echo $$ > "$t" || fail "echo could not write $t: check the free disk space"
    told=
    waited=0
    until ln "$t" "$L" 2>/dev/null; do
        pid=$(cat "$L" 2>/dev/null)
        if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
            [ -n "$told" ] || say "Waiting for another Volant run (pid $pid) to finish installing the Python runtime ..."
            told=1
            waited=$((waited + 1))
            if [ "$waited" -ge 900 ]; then
                rm -f "$t"
                fail "another Volant run (pid $pid) is still installing the Python runtime: wait for it to finish, or delete $L if that process is not Volant"
            fi
            sleep 1
        else
            rm -f "$L"
        fi
    done
    rm -f "$t"
    trap 'rm -f "$L"; [ -z "${W:-}" ] || rm -rf "$W"' EXIT
}

# A working directory next to the runtime, after deleting what killed installs left.
work() {
    for old in "$R/.$ID.partial-"*; do [ ! -e "$old" ] || rm -rf "$old"; done
    W=$(mktemp -d "$R/.$ID.partial-XXXXXX") || fail "mktemp could not create a directory in $R: check the free disk space"
}

fetch() { # url sha256 file
    case $1 in https://*) ;; *) fail "only https downloads are supported, not $1" ;; esac
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL --proto =https --proto-redir =https --retry 2 --connect-timeout 30 -o "$3.part" "$1" \
            || fail "curl could not download $1 (exit status $?): check the network connection, the proxy settings (https_proxy) and the free disk space, then try again"
    elif command -v wget >/dev/null 2>&1; then
        wget -q -T 30 -O "$3.part" "$1" \
            || fail "wget could not download $1 (exit status $?): check the network connection, the proxy settings (https_proxy) and the free disk space, then try again"
    else
        fail "neither curl nor wget is installed, and Volant needs one to download its Python: install curl"
    fi
    got=$(sha256sum "$3.part") || fail "sha256sum could not read the download of $1"
    got=${got%% *}
    if [ "$got" != "$2" ]; then
        rm -f "$3.part"
        fail "the download of $1 does not match its pinned hash (expected sha256 $2, got $got), so it was deleted; try again, and report it if it happens again"
    fi
    mv "$3.part" "$3" || fail "mv could not move the download of $1: check the free disk space"
}

untar() { # archive dir
    command -v tar >/dev/null 2>&1 || fail "tar is not installed, and Volant needs it to unpack its Python: install tar"
    mkdir -p "$2" || fail "mkdir could not create $2: check the free disk space"
    tar -xzf "$1" -C "$2" || fail "tar could not unpack $1 into $2: check the free disk space, then try again"
}

# The runtime's interpreter with only the environment it needs, as `python_command` runs it.
py() {
    p=$1
    shift
    env -i PATH="$PATH" HOME="$HOME" LANG="${LANG:-C.UTF-8}" PYTHONNOUSERSITE=1 \
        PIP_DISABLE_PIP_VERSION_CHECK=1 PIP_NO_INPUT=1 "$p" -I "$@" </dev/null
}

probe() { # python version
    found=$(py "$1" -c 'import sys, ansible; sys.stdout.write(ansible.__version__)' 2>"$W/probe.err")
    [ "$found" = "$2" ] || fail "the runtime does not import ansible-core $2 after its install (it found \"$found\": $(cat "$W/probe.err"))"
}

made() { mkdir -p "$R" || fail "mkdir could not create $R: check the free disk space and the permissions"; }

case $op in
root)
    root
    ;;
triple)
    uname -m
    ldd --version 2>&1 | head -n 1
    if [ -e "/lib/ld-musl-$(uname -m).so.1" ]; then echo musl-loader; fi
    ;;
installed) # id
    d=$(root)/$1
    if installed "$d"; then printf '%s\n' "$d"; fi
    ;;
facts) # id script: the runtimes directory and the distribution, then, when the runtime is
    # installed, its directory and what the script, run by its interpreter, says of it: nothing
    # when the interpreter fails, which leaves the rest of the answer standing
    R=$(root)
    printf '%s\n%s\n' "$R" "${WSL_DISTRO_NAME:-}"
    installed "$R/$1" || exit 0
    printf '%s\n' "$R/$1"
    said=$("$R/$1/python/bin/python3" -P -c "$2" "$R/$1/python/bin/python3" "$R/$1/RUNTIME.json" </dev/null 2>/dev/null) \
        && printf '%s\n' "$said"
    exit 0
    ;;
list)
    for d in "$(root)"/*; do if installed "$d"; then basename "$d"; fi; done
    ;;
install) # id python-url python-sha256 python-file ansible-core record [name version url sha256 file]...
    R=$(root) ID=$1
    D=$R/$ID
    if installed "$D"; then printf '%s\n' "$D"; exit 0; fi
    made
    lock
    if installed "$D"; then printf '%s\n' "$D"; exit 0; fi
    work
    say "Installing Volant's Python runtime ($ID) ..."
    mkdir -p "$W/downloads/wheels" "$W/runtime" || fail "mkdir could not create $W: check the free disk space"
    fetch "$2" "$3" "$W/downloads/$4"
    untar "$W/downloads/$4" "$W/runtime"
    P=$W/runtime/python/bin/python3
    core=$5
    record=$6
    shift 6
    list=$W/downloads/wheels/requirements.txt
    : > "$list" || fail "sh could not write $list: check the free disk space"
    while [ $# -ge 5 ]; do
        fetch "$3" "$4" "$W/downloads/wheels/$5"
        printf '%s==%s --hash=sha256:%s\n' "$1" "$2" "$4" >> "$list"
        shift 5
    done
    py "$P" -m pip install --isolated --no-cache-dir --no-index --find-links "$W/downloads/wheels" \
        --require-hashes --only-binary :all: --no-warn-script-location --quiet \
        --requirement "$list" 2>"$W/pip.err" \
        || fail "pip could not install ansible-core into the runtime: $(cat "$W/pip.err"); check the free disk space, then run \`volant runtime install\` again"
    probe "$P" "$core"
    printf '%s\n' "$record" > "$W/runtime/RUNTIME.json" || fail "sh could not write $W/runtime/RUNTIME.json: check the free disk space"
    if ! mv "$W/runtime" "$D"; then
        installed "$D" || fail "mv could not move the runtime into $D: check the free disk space, then run \`volant runtime install\` again"
    fi
    printf '%s\n' "$D"
    ;;
install-from) # id archive ansible-core: prints the record between `record` and `end`, reads go or stop
    R=$(root) ID=$1
    D=$R/$ID
    if installed "$D"; then printf 'installed %s\n' "$D"; exit 0; fi
    made
    lock
    if installed "$D"; then printf 'installed %s\n' "$D"; exit 0; fi
    work
    untar "$2" "$W"
    if [ ! -f "$W/$ID/RUNTIME.json" ]; then
        held=$(ls -A "$W" | tr '\n' ' ')
        fail "$2 is not a runtime this host can install: it holds no $ID (it holds ${held:-nothing}): pack it with the same Volant release"
    fi
    printf 'record\n'
    cat "$W/$ID/RUNTIME.json"
    printf '\nend\n'
    read -r answer || exit 0
    [ "$answer" = go ] || exit 0
    [ -f "$W/$ID/python/bin/python3" ] || fail "$2 is not a runtime this host can install: it holds no python/bin/python3"
    probe "$W/$ID/python/bin/python3" "$3"
    if ! mv "$W/$ID" "$D"; then
        installed "$D" || fail "mv could not move the runtime into $D: check the free disk space, then run the command again"
    fi
    printf 'installed %s\n' "$D"
    ;;
extras) # id set modules entry [name version url sha256 file]...: entry is the set's record, as JSON
    R=$(root) ID=$1
    D=$R/$ID
    P=$D/python/bin/python3
    installed "$D" || fail "$ID is not installed: run \`volant runtime install\` first"
    lock
    set=$2 modules=$3 entry=$4
    shift 4
    has='import json, sys; sys.exit(sys.argv[2] not in json.load(open(sys.argv[1])).get("extras", {}))'
    if py "$P" -c "$has" "$D/RUNTIME.json" "$set" 2>/dev/null; then exit 0; fi
    work
    say "Installing the \"$set\" runtime extras into $ID ..."
    list=$W/requirements.txt
    : > "$list" || fail "sh could not write $list: check the free disk space"
    while [ $# -ge 5 ]; do
        fetch "$3" "$4" "$W/$5"
        printf '%s==%s --hash=sha256:%s\n' "$1" "$2" "$4" >> "$list"
        shift 5
    done
    py "$P" -m pip install --isolated --no-cache-dir --no-index --find-links "$W" \
        --require-hashes --only-binary :all: --no-deps --no-warn-script-location --quiet \
        --requirement "$list" 2>"$W/pip.err" \
        || fail "pip could not install the \"$set\" extras into the runtime: $(cat "$W/pip.err"); check the free disk space, then run \`volant runtime install --extras $set\` again"
    py "$P" -c "import $modules" 2>"$W/probe.err" \
        || fail "the runtime does not import $modules after the \"$set\" extras were installed: $(cat "$W/probe.err")"
    add='import json, os, sys
path, name, entry = sys.argv[1:]
with open(path) as f:
    record = json.load(f)
record.setdefault("extras", {})[name] = json.loads(entry)
with open(path + ".partial", "w") as f:
    f.write(json.dumps(record, indent=2) + "\n")
os.replace(path + ".partial", path)'
    py "$P" -c "$add" "$D/RUNTIME.json" "$set" "$entry" 2>"$W/record.err" \
        || fail "the runtime could not add the \"$set\" extras to $D/RUNTIME.json: $(cat "$W/record.err"); check the free disk space"
    ;;
pack) # id file
    R=$(root) ID=$1
    installed "$R/$ID" || fail "$ID is not installed: run \`volant runtime install\` first, then pack it"
    command -v tar >/dev/null 2>&1 || fail "tar is not installed, and Volant needs it to pack a runtime: install tar"
    tar -czf "$2.partial" -C "$R" "$ID" || { rm -f "$2.partial"; fail "tar could not pack $ID into $2: check the free disk space and the directory's permissions"; }
    mv "$2.partial" "$2" || { rm -f "$2.partial"; fail "mv could not write $2"; }
    set -- "$(sha256sum "$2")" || fail "sha256sum could not read $2 back"
    printf '%s\n' "${1%% *}"
    ;;
sha256) # file
    got=$(sha256sum "$1") || fail "sha256sum could not read $1"
    printf '%s\n' "${got%% *}"
    ;;
remove) # id
    R=$(root) ID=$1
    [ -e "$R/$ID" ] || exit 0
    lock
    rm -rf "$R/$ID" || fail "rm could not delete $R/$ID"
    echo removed
    ;;
remove-all)
    R=$(root)
    for d in "$R"/*; do if installed "$d"; then basename "$d"; fi; done
    if [ -e "$R" ]; then rm -rf "$R" || fail "rm could not delete $R"; fi
    ;;
*)
    fail "unknown operation $op"
    ;;
esac
