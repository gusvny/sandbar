#!/bin/sh
set -eu
cd "$(dirname "$0")"

probe=${TMPDIR:-/tmp}/verify-layout.$$.probe
if ! ( : > "$probe" ) 2>/dev/null; then
    printf '%s\n' "layout: could not check: this shell cannot create a temporary file in ${TMPDIR:-/tmp}, and a check that measured nothing is not a pass" >&2
    exit 1
fi
rm -f "$probe" 2>/dev/null || true

limit=1500
ratchet=layout-ratchet.txt
tab=$(printf '\t')

allowed=$limit
listed=
lookup() {
    path=$1
    allowed=$limit
    listed=
    if [ ! -f "$ratchet" ]; then
        return 0
    fi
    while IFS= read -r entry || [ -n "$entry" ]; do
        case "$entry" in
            '') continue ;;
            *"$tab"*) ;;
            *)
                printf '%s\n' "layout: $ratchet: an entry is not path<TAB>lines: $entry" >&2
                exit 1
                ;;
        esac
        name=${entry%%"$tab"*}
        count=${entry#*"$tab"}
        case "$count" in
            ''|*[!0-9]*)
                printf '%s\n' "layout: $ratchet: the entry for $name carries no line count: $entry" >&2
                exit 1
                ;;
        esac
        if [ "$name" = "$path" ]; then
            listed=1
            allowed=$count
        fi
    done < "$ratchet"
    return 0
}

files=$(git -c core.quotePath=false ls-files --cached --others --exclude-standard -- '*.rs' 2>/dev/null) || files=
if [ -z "$files" ]; then
    printf '%s\n' "layout: could not check: git lists no .rs file here (this is not a git checkout, or it holds none); a check that measured nothing is not a pass" >&2
    exit 1
fi

status=0
checked=0
longest=0
longest_path=
set -f
IFS='
'
for path in $files; do
    case "$path" in
        '') continue ;;
    esac
    if [ ! -f "$path" ]; then
        continue
    fi
    lines=$(wc -l 2>/dev/null < "$path" | tr -d ' ')
    case "$lines" in
        ''|*[!0-9]*)
            printf '%s\n' "layout: could not check: $path cannot be read here; a check that measured nothing is not a pass" >&2
            exit 1
            ;;
    esac
    checked=$((checked + 1))
    if [ "$lines" -gt "$longest" ]; then
        longest=$lines
        longest_path=$path
    fi
    lookup "$path"
    if [ "$lines" -le "$allowed" ]; then
        continue
    fi
    if [ -n "$listed" ]; then
        base=$(git merge-base HEAD main 2>/dev/null) || base=
        if [ -n "$base" ] && git cat-file -e "$base:$path" 2>/dev/null; then
            carried=$(git show "$base:$path" 2>/dev/null | wc -l | tr -d ' ')
            case "$carried" in
                ''|*[!0-9]*) carried=0 ;;
            esac
            if [ "$carried" -gt "$allowed" ]; then
                allowed=$carried
            fi
        fi
    fi
    if [ "$lines" -gt "$allowed" ]; then
        printf '%s\n' "layout: $path is $lines lines and may not be longer than $allowed: a file $ratchet does not list may not exceed $limit, one it lists may not exceed its entry, and one it lists may be as long as main carries it at the branch point" >&2
        status=1
    fi
done
unset IFS
set +f

if [ "$checked" -eq 0 ]; then
    printf '%s\n' "layout: could not check: git listed .rs files but none of them could be read here; a check that measured nothing is not a pass" >&2
    exit 1
fi
if [ "$status" -ne 0 ]; then
    exit "$status"
fi
printf '%s\n' "layout: $checked .rs file(s) checked; the longest is $longest lines ($longest_path); a file $ratchet does not list may not exceed $limit"
exit 0
