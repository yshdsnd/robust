#!/bin/sh
# Comprehensive smoke & functional test suite for ROBUST applets.
# Usage: sh scripts/smoke-test.sh [path/to/robust]

set -eu

ROBUST_BIN="${1:-./target/release/robust}"
if [ ! -x "$ROBUST_BIN" ]; then
    ROBUST_BIN="./target/debug/robust"
fi
if [ ! -x "$ROBUST_BIN" ]; then
    echo "ERROR: robust binary not found (pass path as \$1)" >&2
    exit 1
fi
ROBUST_BIN="$(realpath "$ROBUST_BIN" 2>/dev/null || echo "$ROBUST_BIN")"

TMPDIR_ROOT="$(mktemp -d /tmp/robust-smoke.XXXXXX)"
trap 'rm -rf "$TMPDIR_ROOT"' EXIT

BINDIR="$TMPDIR_ROOT/bin"
WORKDIR="$TMPDIR_ROOT/work"
mkdir -p "$BINDIR" "$WORKDIR"

"$ROBUST_BIN" --install --copy "$BINDIR" >/dev/null

# Use ROBUST applets via symlinks (argv[0] dispatch)
export PATH="$BINDIR:$PATH"

PASS=0
FAIL=0

ok() {
    PASS=$((PASS + 1))
}

fail() {
    echo "FAIL: $1" >&2
    FAIL=$((FAIL + 1))
}

assert_eq() {
    _desc="$1"
    _got="$2"
    _want="$3"
    if [ "$_got" = "$_want" ]; then
        ok
    else
        fail "$_desc (got='$_got', want='$_want')"
    fi
}

assert_contains() {
    _desc="$1"
    _hay="$2"
    _needle="$3"
    case "$_hay" in
        *"$_needle"*) ok ;;
        *) fail "$_desc (expected '$_needle' in '$_hay')" ;;
    esac
}

assert_ok() {
    _desc="$1"
    shift
    if "$@" >/dev/null 2>&1; then
        ok
    else
        fail "$_desc (command failed: $*)"
    fi
}

cd "$WORKDIR"

echo "==> 1. Driver options"
assert_contains "robust --info" "$("$BINDIR/robust" --info)" "ROBUST"
assert_contains "robust --info --json" "$("$BINDIR/robust" --info --json)" '"applets"'
assert_contains "robust --list --long" "$("$BINDIR/robust" --list --long)" "APPLET"
assert_contains "robust --list --json" "$("$BINDIR/robust" --list --json)" '"name"'
assert_contains "robust --list --extensions" "$("$BINDIR/robust" --list --extensions)" "tsort"

echo "==> 2. Basic utilities & math"
assert_eq "echo" "$(echo hello world)" "hello world"
assert_eq "printf" "$(printf '%s:%03d' foo 7)" "foo:007"
assert_eq "printf -- -h" "$(printf -- '-h')" "-h"
assert_ok "true" true
if false; then fail "false returned 0"; else ok; fi
assert_eq "yes | head" "$(yes ok | head -n 3 | tr '\n' ',')" "ok,ok,ok,"
assert_eq "seq" "$(seq 1 4 | tr '\n' ' ')" "1 2 3 4 "
assert_eq "jot" "$(jot 3 10 | tr '\n' ' ')" "10 11 12 "
assert_eq "expr" "$(expr 6 \* 7)" "42"
assert_eq "expr neg" "$(expr -5 + 3)" "-2"
assert_eq "bc" "$(printf '2 + 3 * 4\n' | bc)" "14"
assert_eq "dc" "$(printf '6 7 * p\n' | dc)" "42"
assert_eq "factor" "$(factor 12)" "12: 2 2 3"
assert_eq "basename" "$(basename /a/b/foo.txt .txt)" "foo"
assert_eq "dirname" "$(dirname /a/b/foo.txt)" "/a/b"
assert_eq "pwd" "$(pwd)" "$WORKDIR"
assert_eq "realpath" "$(realpath .)" "$WORKDIR"
assert_eq "realpath --relative-to" "$(realpath --relative-to=/ "$WORKDIR")" "${WORKDIR#/}"
assert_contains "which ls" "$(which ls)" "/ls"
assert_contains "which --json" "$(which --json ls)" '"path"'
assert_ok "test -d" test -d "$WORKDIR"
assert_ok "[ ! -f ]" [ ! -f "$WORKDIR/no_such_file" ]
assert_ok "pathchk" pathchk /tmp/valid_path
assert_contains "getopt" "$(getopt ab: -a -b val arg1)" "-a -b val -- arg1"
assert_contains "cal" "$(cal 12 2026)" "2026"
assert_contains "ncal" "$(ncal 12 2026)" "2026"

echo "==> 3. Text & stream processing"
printf 'beta\nalpha\ngamma\nalpha\n' > words.txt
assert_eq "cat" "$(cat words.txt | wc -l | tr -d ' ')" "4"
assert_eq "head" "$(head -n 2 words.txt | tr '\n' ',')" "beta,alpha,"
assert_eq "tail" "$(tail -n 2 words.txt | tr '\n' ',')" "gamma,alpha,"
assert_eq "sort -u" "$(sort -u words.txt | tr '\n' ',')" "alpha,beta,gamma,"
assert_eq "uniq -c" "$(sort words.txt | uniq -c | wc -l | tr -d ' ')" "3"
assert_contains "uniq --json" "$(sort words.txt | uniq --json)" '"count":2'
assert_contains "wc --json" "$(wc --json words.txt)" '"lines":4'
assert_eq "grep" "$(grep -c alpha words.txt)" "2"
assert_eq "egrep" "$(egrep -c 'alpha|gamma' words.txt)" "3"
assert_eq "fgrep" "$(fgrep -c beta words.txt)" "1"
assert_contains "grep --json" "$(grep --json alpha words.txt)" '"line"'
assert_eq "sed" "$(printf 'hello world\n' | sed 's/world/robust/')" "hello robust"
assert_eq "awk" "$(printf 'a 10\nb 20\n' | awk '{s+=$2} END{print s}')" "30"
assert_eq "cut" "$(printf 'a:b:c\n' | cut -d: -f2)" "b"
assert_eq "cut --complement" "$(printf 'a:b:c\n' | cut -d: --complement -f2)" "a:c"
assert_eq "tr" "$(printf 'abc\n' | tr a-z A-Z)" "ABC"
assert_eq "rev" "$(printf 'abcd\n' | rev)" "dcba"
assert_eq "nl" "$(printf 'x\ny\n' | nl -ba | wc -l | tr -d ' ')" "2"
assert_eq "expand" "$(printf 'a\tb\n' | expand -t 4)" "a   b"
assert_eq "unexpand" "$(printf '    x\n' | unexpand -t 4 | od -An -tx1 | tr -d ' \n')" "09780a"
assert_eq "fold" "$(printf 'abcdef\n' | fold -w 3 | tr '\n' ',')" "abc,def,"
assert_eq "fmt" "$(printf 'a\nb\nc\n' | fmt -w 20)" "a b c"
assert_eq "colrm" "$(printf 'abcdef\n' | colrm 2 4)" "aef"
assert_eq "col" "$(printf 'a\010b\n' | col -b)" "b"
printf '1 a\n2 b\n' > j1.txt
printf '1 X\n2 Y\n' > j2.txt
assert_eq "join" "$(join j1.txt j2.txt | head -n 1)" "1 a X"
assert_eq "paste" "$(paste -d, j1.txt j2.txt | head -n 1)" "1 a,1 X"
printf 'a\nb\nc\n' > c1.txt
printf 'b\nc\nd\n' > c2.txt
assert_eq "comm -12" "$(comm -12 c1.txt c2.txt | tr '\n' ',')" "b,c,"
assert_eq "look" "$(look b c1.txt)" "b"
assert_eq "tsort" "$(printf 'a b\nb c\n' | tsort | tr '\n' ',')" "a,b,c,"
assert_contains "tsort --json" "$(printf 'a b\n' | tsort --json)" '"order"'
assert_contains "tsort --mermaid" "$(printf 'a b\n' | tsort --mermaid)" "flowchart"
assert_eq "rs" "$(printf '1 2 3 4\n' | rs 2 2 | wc -l | tr -d ' ')" "2"
assert_contains "column -t" "$(printf 'a b\nccc d\n' | column -t)" "ccc"
assert_contains "pr" "$(printf 'hello\n' | pr -t)" "hello"
assert_ok "split" split -l 2 words.txt sp_
assert_ok "csplit" csplit -s words.txt /gamma/
assert_eq "strings" "$(printf '\0\0hello\0\0' | strings -n 4)" "hello"
assert_eq "vis/unvis" "$(printf 'a\tb\n' | vis | unvis)" "$(printf 'a\tb\n')"
assert_eq "tee" "$(printf 'hi\n' | tee tee.out)" "hi"
assert_eq "tee file" "$(cat tee.out)" "hi"
assert_ok "cmp same" cmp c1.txt c1.txt
if cmp -s c1.txt c2.txt; then fail "cmp diff returned 0"; else ok; fi
diff -u c1.txt c2.txt > c.patch || true
cp c1.txt c1_copy.txt
assert_ok "patch" patch -s c1_copy.txt c.patch
assert_ok "patch result" cmp c1_copy.txt c2.txt
assert_contains "diff --json" "$(diff -u --json c1.txt c2.txt || true)" '"hunks"'
assert_contains "less --md" "$(printf '# Title\n\n| A | B |\n|---|---|\n| 1 | 2 |\n' | less --md)" "Title"

echo "==> 4. Encoding & hashing"
assert_eq "base64" "$(printf 'hello' | base64 | base64 -d)" "hello"
assert_eq "uuencode/uudecode" "$(printf 'hello' | uuencode test.bin | uudecode -p)" "hello"
assert_eq "b64encode/b64decode" "$(printf 'hello' | b64encode test.bin | b64decode -p)" "hello"
assert_eq "md5" "$(printf 'hello' | md5 -q)" "5d41402abc4b2a76b9719d911017c592"
assert_eq "sha256" "$(printf 'hello' | sha256 -q)" "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
assert_contains "sha256 --json" "$(printf 'hello' | sha256 --json)" "2cf24dba5fb0a30e"
assert_eq "cksum" "$(printf 'hello\n' | cksum | awk '{print $1}')" "3015617425"
assert_ok "sum" sh -c "printf 'hello\n' | sum"
assert_contains "hexdump" "$(printf 'AB' | hexdump -C)" "41 42"
assert_contains "hd" "$(printf 'AB' | hd)" "41 42"
assert_contains "od" "$(printf 'AB' | od -tx1)" "41"

echo "==> 5. Archives & compression"
printf 'archive payload 1234567890\n' > payload.txt
assert_eq "gzip/gunzip" "$(gzip -c payload.txt | gunzip -c)" "archive payload 1234567890"
assert_eq "bzip2/bunzip2" "$(bzip2 -c payload.txt | bunzip2 -c)" "archive payload 1234567890"
assert_eq "xz/unxz" "$(xz -c payload.txt | unxz -c)" "archive payload 1234567890"
assert_eq "zstd/unzstd" "$(zstd -c payload.txt | unzstd -c)" "archive payload 1234567890"
assert_eq "compress/uncompress" "$(compress -c payload.txt | uncompress -c)" "archive payload 1234567890"
mkdir -p tardir && cp payload.txt tardir/p.txt
assert_ok "tar -czf" tar -czf test.tar.gz tardir
assert_contains "tar -tzf" "$(tar -tzf test.tar.gz)" "p.txt"
mkdir -p tarout && assert_ok "tar -xzf" tar -xzf test.tar.gz -C tarout
assert_ok "tar extract match" cmp payload.txt tarout/tardir/p.txt
assert_ok "tar -cJf" tar -cJf test.tar.xz tardir
assert_ok "tar --zstd" tar --zstd -cf test.tar.zst tardir
assert_ok "pax" sh -c "pax -w tardir | pax | grep -q p.txt"

echo "==> 6. File & disk operations"
assert_ok "mkdir -p" mkdir -p d1/d2
assert_ok "touch" touch d1/d2/f.txt
assert_ok "chmod" chmod 0640 d1/d2/f.txt
assert_ok "ln -s" ln -s f.txt d1/d2/link.txt
assert_eq "readlink" "$(readlink d1/d2/link.txt)" "f.txt"
assert_ok "cp -R" cp -R d1 d1_copy
assert_ok "mv" mv d1_copy d1_moved
assert_ok "install" install -m 0755 payload.txt installed.txt
assert_ok "truncate" truncate -s 10 installed.txt
assert_eq "stat size" "$(stat -f %z installed.txt)" "10"
assert_contains "stat --json" "$(stat --json installed.txt)" '"size":10'
assert_contains "ls --json" "$(ls --json d1/d2)" '"name"'
assert_contains "find --json" "$(find d1 -name '*.txt' --json)" "f.txt"
assert_contains "du --json" "$(du -s --json d1)" '"path"'
assert_contains "df --json" "$(df --json .)" '"mounted_on"'
assert_eq "dd" "$(printf 'abcdef' | dd bs=3 count=1 2>/dev/null)" "abc"
assert_ok "mkfifo" mkfifo mypipe
assert_ok "link/unlink" sh -c "link payload.txt payload.hl && unlink payload.hl"
assert_ok "rm -rf" rm -rf d1 d1_moved mypipe
assert_ok "rmdir" sh -c "mkdir emp && rmdir emp"
assert_ok "mktemp" sh -c 'f=$(mktemp ./mt.XXXXXX) && rm -f "$f"'
assert_ok "fsync" fsync payload.txt

echo "==> 7. Process & system utilities"
assert_contains "uname --json" "$(uname --json)" '"sysname"'
assert_contains "hostname --json" "$(hostname --json)" '"hostname"'
assert_contains "nproc --json" "$(nproc --json)" '"nproc"'
assert_contains "id --json" "$(id --json)" '"uid"'
assert_ok "whoami" whoami
assert_ok "groups" groups
assert_contains "date --json" "$(date --json)" '"epoch"'
assert_eq "env" "$(env -i FOO=bar "$BINDIR/printenv" FOO)" "bar"
assert_contains "printenv --json" "$(env -i FOO=bar "$BINDIR/printenv" --json)" '"FOO":"bar"'
assert_ok "ps" ps $$
assert_contains "ps --json" "$(ps --json $$)" '"pid"'
sleep 5 &
_SPID=$!
assert_ok "pgrep" pgrep -f "sleep 5"
kill "$_SPID" 2>/dev/null || true
wait "$_SPID" 2>/dev/null || true
assert_ok "nice" nice -n 0 true
assert_ok "timeout" timeout 5 true
assert_ok "time" time true
assert_ok "sleep" sleep 0
assert_eq "xargs" "$(printf 'a b c\n' | xargs echo)" "a b c"
assert_ok "uuidgen" uuidgen
assert_ok "getconf" getconf PAGE_SIZE
assert_ok "getent" getent passwd root
assert_ok "lockf" lockf lock.tmp true
assert_contains "ts" "$(printf 'hi\n' | ts '%Y')" "20"

echo "==> 8. rosh (ROBUST Shell)"
assert_contains "rosh basic" "$(rosh -c 'x=3; echo $((x * 4))')" "12"
assert_contains "rustee --help" "$(rustee --help)" "Ctrl-U"
assert_contains "rustee --version" "$(rustee --version)" "rustee (ROBUST)"
assert_contains "bsddialog --version" "$(bsddialog --version)" "ROBUST bsddialog"
assert_contains "bsddialog --help" "$(bsddialog --help)" "--menu"
assert_contains "bsddialog --print-maxsize" "$(bsddialog --print-maxsize)" "MaxSize:"
assert_contains "dialog --version" "$(dialog --version)" "ROBUST bsddialog"
assert_ok "clear" clear
assert_contains "uptime" "$(uptime)" "load averages:"
assert_contains "uptime --json" "$(uptime --json)" '"load_averages"'
assert_eq "envsubst" "$(FOO=bar BAZ=qux sh -c 'printf "\$FOO-\${BAZ}" | envsubst')" "bar-qux"
assert_contains "rowatch --help" "$(rowatch --help)" "--interval"
assert_contains "unzip --help" "$(unzip --help)" "Shift_JIS"
assert_eq "rosh alias" "$(rosh -c 'alias g="echo OK"; g')" "OK"
assert_eq "rosh =cmd" "$(rosh -c 'p==sh; [ -x "$p" ] && echo FOUND')" "FOUND"
assert_eq "rosh case ;&" "$(rosh -c 'o=""; case a in a) o=1 ;& *) o="${o}2" ;; esac; echo "$o"')" "12"
assert_eq "rosh local -" "$(rosh -c 'f() { local -; set -f; }; f; case "$-" in *f*) echo BAD;; *) echo GOOD;; esac')" "GOOD"
if [ -f /etc/rc ]; then
    assert_ok "rosh -n /etc/rc" rosh -n /etc/rc
fi
if [ -f /etc/rc.subr ]; then
    assert_ok "rosh -n /etc/rc.subr" rosh -n /etc/rc.subr
fi

echo "==> Summary: PASS=$PASS FAIL=$FAIL"
if [ "$FAIL" -ne 0 ]; then
    exit 1
fi
