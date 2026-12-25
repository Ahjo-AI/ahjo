#!/bin/sh
# Scratch-only tracker fixture: a small bd that holds its state in the
# project's .beads folder, as real bd answers, so tests read the store
# itself. Each Bead is a folder of one file per field; .beads/links holds
# one link a line as `from to type`; .beads/calls records every call's
# arguments, one a line, and .beads/actors who made it, a tab before the
# command and its first argument; the actor is a flag before the command, and
# one after it is no flag; a Bead's comments are numbered folders under its
# comments folder, each holding author and text. It refuses as bd does: a missing Bead, an unknown
# status, a cycle, a pair already linked another way, a claim on a Bead
# someone else holds or a closed one. While .beads/busy names a command
# on a line of its own, a call of it gets no answer; .beads/busy-after-change becomes that file once an
# update or a comment is made.
# A test holds back a create, an update or a close with .beads/held, until it takes it away, and
# has a create, an update or a comment refused with .beads/refuses.
# With .beads/no-counts it says of no Bead how many comments it has.
# A write changes the store's Dolt manifest, as real bd's does, so a node that
# watches the store reads it again; ahjo_testkit::beads makes the store with
# one, and changes it for what a test writes by itself.
set -eu
actor=node-user
while :; do
  case "$1" in
    --json) shift ;;
    --actor=*) actor=${1#--actor=}; shift ;;
    *) break ;;
  esac
done
asked="$1 ${2:-}"
printf '%s\n' "$*" >> .beads/calls
printf '%s\t%s\n' "$actor" "$1 ${2:-}" >> .beads/actors
prefix=$(cat .beads/prefix)
touch .beads/links
if grep -qxF -- "$1" .beads/busy 2>/dev/null; then exec sleep 600; fi
if [ -f .beads/busy-after-change ] && { [ "$1" = update ] || [ "$1 ${2:-}" = 'comments add' ]; }; then
  trap 'mv .beads/busy-after-change .beads/busy' EXIT
fi

need() {
  [ -d ".beads/$1" ] || { printf 'Error resolving %s: no issue found matching "%s"\n' "$1" "$1" >&2; exit 1; }
}

field() {
  cat ".beads/$1/$2" 2>/dev/null || true
}

# Its input as a JSON string holds it: text has lines, quotes and backslashes.
json() {
  sed 's/\\/\\\\/g; s/"/\\"/g' | awk 'NR > 1 { printf "\\n" } { printf "%s", $0 }'
}

# A field as JSON holds it.
written() {
  [ -s ".beads/$1/$2" ] || return 0
  json < ".beads/$1/$2"
}

# Keeps the text of a --field=text flag as that field.
text() {
  name=${2%%=*}
  printf '%s' "${2#*=}" > ".beads/$1/${name#--}"
}

show() {
  id=$1
  printf '{"id":"%s","title":"%s","status":"%s","issue_type":"%s","created_at":"2026-11-01T00:00:00Z","updated_at":"2026-11-01T00:00:00Z"' \
    "$id" "$(written "$id" title)" "$(field "$id" status)" "$(field "$id" type)"
  printf ',"priority":%s' "$(field "$id" priority)"
  printf ',"description":"%s"' "$(written "$id" description)"
  printf ',"acceptance_criteria":"%s","notes":"%s","design":"%s"' \
    "$(written "$id" acceptance)" "$(written "$id" notes)" "$(written "$id" design)"
  [ -n "$(field "$id" assignee)" ] && printf ',"assignee":"%s"' "$(field "$id" assignee)"
  [ -n "$(field "$id" parent)" ] && printf ',"parent":"%s"' "$(field "$id" parent)"
  [ -n "$(field "$id" reason)" ] && printf ',"close_reason":"%s"' "$(written "$id" reason)"
  comments=$(ls ".beads/$id/comments" 2>/dev/null | wc -l)
  [ -f .beads/no-counts ] || printf ',"comment_count":%d' "$comments"
  printf ',"labels":['
  sep=''
  while IFS= read -r label; do
    [ -n "$label" ] || continue
    printf '%s"%s"' "$sep" "$label"
    sep=,
  done < ".beads/$id/labels"
  printf '],"dependencies":['
  sep=''
  while read -r from to kind; do
    [ "$from" = "$id" ] || continue
    printf '%s{"issue_id":"%s","depends_on_id":"%s","type":"%s"}' "$sep" "$from" "$to" "$kind"
    sep=,
  done < .beads/links
  [ -n "$(field "$id" parent)" ] && printf '%s{"issue_id":"%s","depends_on_id":"%s","type":"parent-child"}' "$sep" "$id" "$(field "$id" parent)"
  printf ']}'
}

link() {
  existing=$(awk -v f="$1" -v t="$2" '$1 == f && $2 == t { print $3 }' .beads/links)
  if [ -n "$existing" ] && [ "$existing" != "$3" ]; then
    printf '{"error":"dependency %s -> %s already exists with type \\"%s\\" (requested \\"%s\\")"}\n' "$1" "$2" "$existing" "$3"
    exit 1
  fi
  if [ "$3" = blocks ] && grep -qx "$2 $1 blocks" .beads/links; then
    printf '{"error":"adding dependency would create a cycle"}\n'
    exit 1
  fi
  [ -n "$existing" ] || printf '%s %s %s\n' "$1" "$2" "$3" >> .beads/links
}

unlink() {
  grep -v "^$1 $2 " .beads/links > .beads/links.new || true
  mv .beads/links.new .beads/links
}

case "$1" in
  config)
    printf '{"value":"%s"}\n' "$prefix"
    ;;
  create)
    while [ -e .beads/held ]; do sleep 0.02; done
    [ ! -e .beads/refuses ] || { printf 'Error: the store is locked\n' >&2; exit 1; }
    title=$2
    [ "$3" = --stdin ]
    description=$(cat; printf x)
    description=${description%x}
    [ "$4" = -t ]
    kind=$5
    count=$(cat .beads/count 2>/dev/null || printf 0)
    count=$((count + 1))
    printf '%s' "$count" > .beads/count
    id="$prefix-$count"
    mkdir ".beads/$id"
    printf '%s' "$title" > ".beads/$id/title"
    printf '%s' "$description" > ".beads/$id/description"
    printf '%s' "$kind" > ".beads/$id/type"
    printf 'open' > ".beads/$id/status"
    printf '2' > ".beads/$id/priority"
    : > ".beads/$id/labels"
    shift 5
    for arg in "$@"; do
      case "$arg" in
        --acceptance=*|--notes=*|--design=*) text "$id" "$arg" ;;
        *) printf 'unexpected create argument: %s\n' "$arg" >&2; exit 1 ;;
      esac
    done
    printf '{"id":"%s"}\n' "$id"
    ;;
  list)
    printf '['
    separator=''
    for item in .beads/"$prefix"-*; do
      [ -d "$item" ] || continue
      printf '%s' "$separator"
      show "${item##*/}"
      separator=,
    done
    printf ']\n'
    ;;
  update)
    id=$2
    need "$id"
    while [ -e .beads/held ]; do sleep 0.02; done
    [ ! -e .beads/refuses ] || { printf 'Error: the store is locked\n' >&2; exit 1; }
    shift 2
    claim=''
    for arg in "$@"; do
      case "$arg" in
        --claim) claim=yes ;;
        --title=*) printf '%s' "${arg#--title=}" > ".beads/$id/title" ;;
        --description=*) printf '%s' "${arg#--description=}" > ".beads/$id/description" ;;
        --acceptance=*|--notes=*|--design=*) text "$id" "$arg" ;;
        --priority=*) printf '%s' "${arg#--priority=}" > ".beads/$id/priority" ;;
        --type=*) printf '%s' "${arg#--type=}" > ".beads/$id/type" ;;
        --assignee=*) printf '%s' "${arg#--assignee=}" > ".beads/$id/assignee" ;;
        --add-label=*) printf '%s\n' "${arg#--add-label=}" >> ".beads/$id/labels" ;;
        --remove-label=*)
          grep -vx "${arg#--remove-label=}" ".beads/$id/labels" > ".beads/$id/labels.new" || true
          mv ".beads/$id/labels.new" ".beads/$id/labels"
          ;;
        --parent=*)
          parent=${arg#--parent=}
          [ -z "$parent" ] || need "$parent"
          printf '%s' "$parent" > ".beads/$id/parent"
          ;;
        --status=*)
          case "${arg#--status=}" in
            open|in_progress|blocked|deferred|closed) printf '%s' "${arg#--status=}" > ".beads/$id/status" ;;
            *) printf '{"error":"invalid status \\"%s\\" (built-in: open, in_progress, blocked, deferred, closed)"}\n' "${arg#--status=}"; exit 1 ;;
          esac
          ;;
        *) printf 'unexpected update argument: %s\n' "$arg" >&2; exit 1 ;;
      esac
    done
    if [ -n "$claim" ]; then
      holder=$(field "$id" assignee)
      if [ -n "$holder" ] && [ "$holder" != "$actor" ]; then
        printf 'Error claiming %s: issue already claimed by %s\n' "$id" "$holder" >&2
        exit 1
      fi
      if [ "$(field "$id" status)" = closed ]; then
        printf 'Error claiming %s: issue not claimable: status closed\n' "$id" >&2
        exit 1
      fi
      printf '%s' "$actor" > ".beads/$id/assignee"
      printf 'in_progress' > ".beads/$id/status"
    fi
    printf '['
    show "$id"
    printf ']\n'
    ;;
  close)
    need "$2"
    while [ -e .beads/held ]; do sleep 0.02; done
    printf 'closed' > ".beads/$2/status"
    case "${3:-}" in --reason=*) printf '%s' "${3#--reason=}" > ".beads/$2/reason" ;; esac
    printf '['
    show "$2"
    printf ']\n'
    ;;
  reopen)
    need "$2"
    printf 'open' > ".beads/$2/status"
    : > ".beads/$2/reason"
    printf '['
    show "$2"
    printf ']\n'
    ;;
  supersede)
    need "$2"
    new=${3#--with=}
    need "$new"
    link "$2" "$new" supersedes
    printf 'closed' > ".beads/$2/status"
    printf '{"superseded":"%s","replacement":"%s","status":"closed"}\n' "$2" "$new"
    ;;
  duplicate)
    need "$2"
    canonical=${3#--of=}
    need "$canonical"
    link "$2" "$canonical" duplicates
    printf 'closed' > ".beads/$2/status"
    printf '{"duplicate":"%s","canonical":"%s","status":"closed"}\n' "$2" "$canonical"
    ;;
  dep)
    case "$2" in
      add)
        need "$3"
        need "$4"
        kind=blocks
        case "${5:-}" in --type=*) kind=${5#--type=} ;; esac
        link "$3" "$4" "$kind"
        printf '{"issue_id":"%s","depends_on_id":"%s","type":"%s","status":"added"}\n' "$3" "$4" "$kind"
        ;;
      relate)
        need "$3"
        need "$4"
        link "$3" "$4" relates-to
        link "$4" "$3" relates-to
        printf '{"id1":"%s","id2":"%s","related":true}\n' "$3" "$4"
        ;;
      remove)
        unlink "$3" "$4"
        printf '{"issue_id":"%s","depends_on_id":"%s","status":"removed"}\n' "$3" "$4"
        ;;
      list)
        need "$3"
        need "$4"
        printf '['
        sep=''
        while read -r from to kind; do
          [ "$from" = "$3" ] || [ "$from" = "$4" ] || continue
          printf '%s{"issue_id":"%s","depends_on_id":"%s","type":"%s"}' "$sep" "$from" "$to" "$kind"
          sep=,
        done < .beads/links
        for id in "$3" "$4"; do
          parent=$(field "$id" parent)
          [ -n "$parent" ] || continue
          printf '%s{"issue_id":"%s","depends_on_id":"%s","type":"parent-child"}' "$sep" "$id" "$parent"
          sep=,
        done
        printf ']\n'
        ;;
      *) printf 'unexpected bd command: %s\n' "$*" >&2; exit 1 ;;
    esac
    ;;
  comments)
    if [ "$2" = add ]; then
      id=$3
      need "$id"
      [ ! -e .beads/refuses ] || { printf 'Error: the store is locked\n' >&2; exit 1; }
      shift 3
      author=$actor
      case "$1" in --author=*) author=${1#--author=}; shift ;; esac
      [ "$1" = -- ] && [ $# -eq 2 ] || { printf 'unexpected comments arguments: %s\n' "$*" >&2; exit 1; }
      [ -n "$2" ] || { printf '{"error":"comment text cannot be empty"}\n'; exit 1; }
      count=$(ls ".beads/$id/comments" 2>/dev/null | wc -l)
      comment=".beads/$id/comments/$((count + 1))"
      mkdir -p "$comment"
      printf '%s' "$author" > "$comment/author"
      printf '%s' "$2" > "$comment/text"
      printf '{"issue_id":"%s","author":"%s","text":"%s","created_at":"2026-11-02T00:00:00Z"}\n' "$id" "$author" "$(printf '%s' "$2" | json)"
    else
      need "$2"
      printf '['
      sep=''
      n=1
      while [ -d ".beads/$2/comments/$n" ]; do
        printf '%s{"issue_id":"%s","author":"%s","text":"%s","created_at":"2026-11-02T00:%02d:00Z"}' \
          "$sep" "$2" "$(cat ".beads/$2/comments/$n/author")" "$(json < ".beads/$2/comments/$n/text")" "$n"
        sep=,
        n=$((n + 1))
      done
      printf ']\n'
    fi
    ;;
  *) printf 'unexpected bd command: %s\n' "$*" >&2; exit 1 ;;
esac

case "$asked" in
  'comments add') ;;
  config*|list*|comments*|'dep list') exit 0 ;;
esac
# A test that takes the manifest away has a store without one.
[ ! -d .beads/embeddeddolt ] || printf '%s\n' "$asked" >> ".beads/embeddeddolt/$prefix/.dolt/noms/manifest"
