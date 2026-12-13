#!/usr/bin/env bash
# End-to-end test of the macOS app through its accessibility tree, with agent-desktop
# (npm install -g agent-desktop). Drives the real UI on a throwaway database: browse,
# edit + Write Changes, Revert, the SQL editor, History, integrity check, column resize,
# column filters (= <> != contains), a 300000-row table (rows on screen fill in after ⌘↓,
# two filters, a mouse-wheel fling, a resize, a tab switch, a sort and an edit; a view still
# pages), the cell inspector opening on click, the close
# prompt, opening any extension (File › Open, Finder, Open With), the Dock icon's recent
# databases, encrypt / unlock / change / remove encryption (change and remove need the
# current password), saved passwords (Settings list, auto-unlock by keyword, the Unlock
# dialog's menu and Save checkbox, export / import), then the Help menu, Settings and About, the one-time update question,
# the blank-window watchdog (Reload keeps pending changes), a test crash and the report the
# next launch offers, and that the logs folder holds no paths, keys or data.
#
# It takes keyboard focus for about a minute (WebView text fields only take real
# keystrokes), so don't type while it runs. It quits Querybook at the end. The
# throwaway databases stay in Recent files (the app's and the Dock's), and their change
# history in the app data.
#
#   scripts/e2e-macos.sh                          # the release bundle in target/
#   scripts/e2e-macos.sh /Applications/Querybook.app
set -uo pipefail

APP=${1:-target/release/bundle/macos/Querybook.app}
[ -d "$APP" ] || { echo "No app at $APP. Build it first: cargo tauri build --bundles app,dmg"; exit 1; }
APP=$(cd "$APP" && pwd)   # open -a needs an absolute path
DIR=$(mktemp -d /tmp/querybook-e2e.XXXXXX)   # shallow: the Open panel's column view shows it unscrolled
DB=$DIR/shop.db
KEY=e2e-pass-42
KEY2=e2e-pass-43
FAILS=0

# ── helpers ──
ad() { agent-desktop "$@" 2>/dev/null; }
q() { sqlite3 "$DB" "$1" 2>&1; }
# Physical (--headed) delivery: keys posted to the process now and then go missing.
# Run an agent-desktop action, retrying while it says a retry is safe (an accessibility read that
# times out while the WebView re-renders comes back "not_delivered", retry "safe").
act() {
  local o
  for _ in 1 2 3; do
    o=$(ad "$@"); jq -e .ok >/dev/null <<<"$o" && return 0
    jq -e '.error.disposition.retry == "safe"' >/dev/null <<<"$o" || break
    sleep 0.3
  done
  return 1
}
# A key aimed at the app first reads its focused element, which can time out (APP_UNRESPONSIVE) in the
# SQL editor and the grid while the app is idle; then post it system-wide, with Querybook in front.
key() {
  act --headed press --app Querybook "$1" || { front; act --headed press "$1"; } ||
    echo "  (key $1 not delivered: is Querybook still in front?)"
}
# Ref of the first element with this role whose text contains $2 (with --exact: whose name is $2).
# Retries for about 10 s: the UI renders asynchronously, and accessibility reads fail while WebKit rebuilds.
ref() {
  local by=--text r; [ "${3:-}" = --exact ] && by=--name
  for _ in $(seq 25); do
    r=$(ad find --app Querybook --role "$1" ${2:+"$by" "$2"} "${@:3}" | jq -r '.data.matches[0].ref_id // empty')
    [ -n "$r" ] && { echo "$r"; return; }
    sleep 0.4
  done
}
click() { local r; r=$(ref "$@"); [ -n "$r" ] && ad click "$r" >/dev/null || echo "  (no $1 \"$2\")"; }
# Sidebar rows are unnamed groups around a text label.
row() {
  ad snapshot --app Querybook --compact | jq -r --arg n "$1" \
    '[.. | objects | select(.role=="group" and .ref_id and any(.children[]?; .role=="statictext" and .name==$n))][0].ref_id' |
    xargs agent-desktop click >/dev/null 2>&1
}
type_into() { act --headed type "$1" "$2" || echo "  (couldn't type into $1)"; }
# Paste SQL into a new SQL tab and run it, once the editor holds it (a run that overtakes the text runs nothing).
# Typed SQL keeps the app's accessibility busy for 5-9 s after (WebKit rebuilds it per keystroke), and
# keys pressed meanwhile go missing; a paste is one edit. Run all is pressed, not ⌘↩: a lost key ran nothing.
run_sql() {
  key cmd+t; wait_text "Write SQL here"; ad focus "$(ref textfield 'Write SQL here')" >/dev/null
  type_cell "$1"; key escape; click button "Run all"   # Escape closes the suggestions
}
# The focused text field (the grid's cell editor, the SQL editor): headed `type` can't target the cell
# editor (no AXFocusedUIElement), and per-key presses drop or double keystrokes, so paste the text over
# the field's, until it holds it, then put the clipboard's text back.
type_cell() {
  local saved; saved=$(pbpaste)
  for _ in 1 2 3; do
    printf %s "$1" | pbcopy; key cmd+a; key cmd+v
    focused_is "$1" && break
    echo "  (the paste didn't land; retrying)"
  done
  printf %s "$saved" | pbcopy
}
wait_text() { ad snapshot --app Querybook -w ":$1" --wait-timeout "${2:-8000}" >/dev/null; }
wait_gone() { ad snapshot --app Querybook --wait-for-gone ":$1" --wait-timeout 8000 >/dev/null; }
see() { wait_text "$2" "${3:-8000}" && check "$1" ok ok || check "$1" "not on screen" "\"$2\""; }
check() { # check "what" actual expected
  if [ "$2" == "$3" ]; then echo "✓ $1"; else echo "✗ $1: got '$2', expected '$3'"; FAILS=$((FAILS + 1)); fi
}
open_db() {
  open -a "$APP" "$DB" && wait_text "${1:-customers}" 15000 || { echo "✗ Querybook didn't open the database; stopping."; exit 1; }
}
quit() { ad close-app Querybook >/dev/null; for _ in 1 2 3 4 5 6 7 8 9 10; do pgrep -xq querybook || { sleep 1; return 0; }; sleep 0.5; done; }   # the pause avoids a relaunch race (error -600)
# Focus the grid (it precedes its first filter field in tab order).
focus_grid() { ad focus "$(ref textfield 'Text = contains')" >/dev/null; key shift+tab; }
# "x y width height" of a ref, in screen points (empty when there's no such ref).
box() { ad get "$1" --property bounds | jq -r '.data.value // empty | "\(.x|round) \(.y|round) \(.width|round) \(.height|round)"'; }
# Same for the first text named $1, read from a snapshot: grid cells aren't interactive, so they get no ref.
text_box() {
  local b
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    b=$(ad snapshot --app Querybook --include-bounds | jq -r --arg n "$1" \
      'first(.. | objects | select(.role == "statictext" and .name == $n and (.bounds.x | type) == "number") | .bounds) // empty | "\(.x|round) \(.y|round) \(.width|round) \(.height|round)"')
    [ -n "$b" ] && { echo "$b"; return; }
    sleep 0.4
  done
}
# The visible tab's filter fields, one per column (hidden tabs are display:none, so not listed).
filter_field() { ad find --app Querybook --role textfield --text 'Text = contains' | jq -r --argjson i "$1" '.data.matches[$i].ref_id // empty'; }
# Physical click in the middle of "x y width height": the grid reacts to mousedown, which an
# accessibility press doesn't send. Refuses when nothing was found (a click at 0,0 opens the Apple menu).
click_box() {
  local x y w h; read -r x y w h <<<"$1"
  [ -n "$h" ] || { echo "  (nothing to click)"; return 1; }
  front; ad --headed mouse-click --xy="$((x + w / 2)),$((y + h / 2))" "${@:2}" >/dev/null
}
# Physical clicks land on whatever window is on top there, so bring Querybook's to the front first.
front() { ad --headed focus-window --app Querybook >/dev/null; }
tap() { click_box "$(box "$1")" "${@:2}"; }
tap_text() { click_box "$(text_box "$1")" "${@:2}"; }
# Replace a filter field's text ("" clears it) and apply it with Return.
# Types over the selected text rather than deleting it first: `type` refocuses the field, and that blur
# would apply the emptied field. Waits for the text before Return, which can overtake it.
set_filter() {
  ad focus "$1" >/dev/null; key cmd+a
  if [ -n "$2" ]; then type_into "$1" "$2"; else key delete; fi
  for _ in 1 2 3 4 5 6 7 8 9 10; do [ "$(ad get "$1" --property value | jq -r '.data.value // ""')" == "$2" ] && break; sleep 0.2; done
  key return
}
# filter_sees "what" field text "count": set the filter, expect the count. A posted Return now and then
# goes missing, so press it once more; on a filter already applied it does nothing.
filter_sees() {
  set_filter "$2" "$3"
  { wait_text "$4" 5000 || { key return; wait_text "$4" 5000; }; } && check "$1" ok ok || check "$1" "not on screen" "\"$4\""
}
# The topmost grid value containing $1 (rows render top to bottom).
first_value() { ad find --app Querybook --role statictext --text "$1" | jq -r '.data.matches[0].name // empty'; }
# Wait until the focused text field holds $1 (the grid's cell editor; the inspector shows the same text, unfocused).
focused_is() { for _ in 1 2 3 4 5 6 7 8 9 10; do [ "$(ad find --app Querybook --role textfield --state focused | jq -r '.data.matches[0].value')" == "$1" ] && return 0; sleep 0.4; done; return 1; }
# What sqlcipher reads from the database with key $1 (an error mentions "not a database").
qk() { printf "PRAGMA key='%s';\nselect name from customers where id=1;\n" "$1" | sqlcipher "$DB" 2>&1 | tail -1; }
# Is the inspector on screen (its Text/JSON/Hex modes, or its empty state)? Its close button has no
# accessible name (WebKit doesn't expose `title` on it), so it's closed from the toolbar's Inspector toggle.
inspector() {
  [ "$(ad find --app Querybook --role button --name Hex --exact | jq '.data.matches | length')$(ad find --app Querybook --text 'Select a cell to inspect it' | jq '.data.matches | length')" != 00 ] && echo true || echo false
}
close_inspector() { [ "$(inspector)" == true ] && click button Inspector && sleep 0.5; }

agent-desktop permissions | jq -e '.data.accessibility.state == "granted"' >/dev/null ||
  { echo "Grant Accessibility first: agent-desktop permissions --guide"; exit 1; }
! pgrep -xq querybook || { echo "Quit Querybook first; the test quits it when done."; exit 1; }
# The test points the Open panel at $DIR through the app's defaults; put them back however it exits.
PREFS=com.kevalthumar.querybook
defaults export $PREFS "$DIR/prefs.plist" 2>/dev/null
trap 'if [ -s "$DIR/prefs.plist" ]; then defaults import $PREFS "$DIR/prefs.plist"; else defaults delete $PREFS NSOSPLastRootDirectory 2>/dev/null; fi' EXIT
# Saved passwords live in the app's config folder: keep the user's aside and start with none, so
# an encrypted file below reaches the Unlock dialog unless a test saved its password.
PWFILE="$HOME/Library/Application Support/com.kevalthumar.querybook/passwords.json"
[ -f "$PWFILE" ] && mv "$PWFILE" "$DIR/passwords.json.saved"
restore_passwords() { if [ -f "$DIR/passwords.json.saved" ]; then mv "$DIR/passwords.json.saved" "$PWFILE"; else rm -f "$PWFILE"; fi; }
trap "$(trap -p EXIT | sed -E "s/^trap -- '(.*)' EXIT$/\1/"); restore_passwords" EXIT

sqlite3 "$DB" <<'SQL'
CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT NOT NULL, email TEXT UNIQUE, notes TEXT);
CREATE TABLE orders (id INTEGER PRIMARY KEY, customer_id INTEGER REFERENCES customers(id), total REAL);
INSERT INTO customers VALUES (1,'Ada','ada@example.com',NULL),(2,'Grace','grace@example.com','vip'),(3,'Linus','linus@example.com',NULL);
INSERT INTO orders VALUES (1,1,50.5),(2,2,250),(3,3,120);
CREATE TABLE readings (id INTEGER PRIMARY KEY, status INTEGER);
INSERT INTO readings (status) VALUES (1),(2),(3),(5),(6),(8);
CREATE TABLE big (id INTEGER PRIMARY KEY, label TEXT, kind TEXT, num INTEGER);
WITH RECURSIVE r(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM r WHERE i < 300000)
INSERT INTO big SELECT i, printf('item-%06d', i), CASE i % 3 WHEN 0 THEN 'alpha' WHEN 1 THEN 'beta' ELSE 'gamma' END, i % 100 FROM r;
CREATE VIEW big_v AS SELECT id, label FROM big WHERE id % 7 = 0;
SQL
# Databases named like app exports: a plain .Shoplog and a SQLCipher .Orders.
SHOPLOG=$DIR/shop.Shoplog ORDERS=$DIR/shop.Orders
cp "$DB" "$SHOPLOG"
command -v sqlcipher >/dev/null &&
  sqlcipher "$DB" "ATTACH DATABASE '$ORDERS' AS v KEY '$KEY'; SELECT sqlcipher_export('v'); DETACH DATABASE v;" >/dev/null
open_db
check "opens the database from Finder" "$(ad list-windows --app Querybook | jq -r '.data[0].title')" "shop.db"

# ── Browse, edit, Write Changes ──
row customers; wait_text ada@example.com
focus_grid; key right; key return            # edit row 1, column "name"
focused_is Ada   # the editor is open (the inspector, opened by the selection, holds "Ada" too)
type_cell "Ada Lovelace"; key return
see "the grid shows the edit as unsaved" "Unsaved changes"
check "an edit waits for Write Changes" "$(q 'select name from customers where id=1')" "Ada"
key cmd+s; wait_gone "Unsaved changes" || { echo "  (⌘S had no effect; pressing it again)"; key cmd+s; wait_gone "Unsaved changes"; }
check "⌘S writes the edit" "$(q 'select name from customers where id=1')" "Ada Lovelace"

# ── Revert ──
close_inspector; tap_text vip; key delete   # notes of row 2 → NULL (the open inspector could cover that cell)
wait_text "Unsaved changes"; click button Revert; sleep 1
check "Revert keeps the file" "$(q 'select notes from customers where id=2')" "vip"
see "Revert restores the grid" vip

# ── SQL editor ──
run_sql "update orders set total = 99 where id = 1"; see "SQL status reads in the singular" "1 statement · 1 row changed"
check "SQL changes wait for Write Changes" "$(q 'select total from orders where id=1')" "50.5"
click button "Write Changes"; wait_gone "Unsaved changes"
check "Write Changes writes SQL changes" "$(q 'select total from orders where id=1')" "99.0"

# ── History, integrity ──
click button History
see "History lists the SQL save" "total 50.5 → 99.0"
see "History lists the grid save" 'name "Ada" → "Ada Lovelace"'
click button Info; click button "Integrity check"
see "integrity check" "Integrity check: no problems found"

# ── Column resize ──
row customers; wait_text grace@example.com
close_inspector   # room for the widened column
read -r hx hy hw hh <<<"$(box "$(ref statictext email --exact)")"
y=$((hy + hh / 2))
read -r fx _ <<<"$(box "$(filter_field 3)")"                # the notes filter starts at the email/notes boundary
read -r vx _ <<<"$(text_box vip)"                           # a notes value in the body
edge=$((fx - 5))                                             # inside the 6px grab strip at email's right edge
front; ad --headed drag --from-xy="$edge,$y" --to-xy="$((edge + 120)),$y" --duration 400 >/dev/null; sleep 0.5
read -r fx2 _ <<<"$(box "$(filter_field 3)")"
read -r vx2 _ <<<"$(text_box vip)"
check "dragging a header edge widens the column (header + filter row)" "$(( (fx2 - fx - 120) ** 2 <= 16 ))" 1
check "the body cells follow the header" "$(( (vx2 - vx - 120) ** 2 <= 16 ))" 1
# The release didn't sort: one header click sorts ascending (a sort left by the drag would make it descending).
tap "$(ref statictext email --exact)"; sleep 0.8
check "after a resize, a header click sorts ascending" "$(first_value @example.com)" "ada@example.com"
tap "$(ref statictext email --exact)"; sleep 0.8
check "a second header click sorts descending" "$(first_value @example.com)" "linus@example.com"
tap "$(ref statictext email --exact)"; sleep 0.8   # back to unsorted
front; ad --headed mouse-click --xy="$((fx2 - 5)),$y" --count 2 >/dev/null; sleep 0.5
read -r fx3 _ <<<"$(box "$(filter_field 3)")"
check "double-clicking the edge fits the column to its values" "$(( fx3 < fx2 - 40 ))" 1

# ── Column filters ──
row readings; see "readings lists its 6 rows" "6 rows"
st=$(filter_field 1)   # id, status
filter_sees "filter !=8 hides the 8s" "$st" "!=8" "5 rows"
filter_sees "filter =8 shows only the 8" "$st" "=8" "1 row"
filter_sees "filter <>8 hides the 8s" "$st" "<>8" "5 rows"
filter_sees "clearing the filter shows all rows" "$st" "" "6 rows"
check "the filter tooltip lists != (and still starts with 'Text = contains')" \
  "$(ad find --app Querybook --role textfield --text 'Text = contains · prefix with = <> !=' | jq -r '.data.matches | length > 0')" true
row customers; wait_text grace@example.com
nm=$(filter_field 1)   # id, name, email, notes
filter_sees "a text filter still means contains" "$nm" "race" "1 row"
filter_sees "clearing it shows all customers" "$nm" "" "3 rows"

# ── Big table: rows on screen never stay blank (scroll, filters, fling, resize, tab switch, sort, edit) ──
# "top bottom" of the grid's visible body: below the filter row, above the window's bottom edge.
grid_span() {
  local fy fh
  read -r _ fy _ fh <<<"$(box "$(filter_field 0)")"
  echo "$((fy + fh)) $(ad list-windows --app Querybook | jq -r '.data[0].bounds | .y + .height | round')"
}
# How many `big` labels are drawn in that span. A row whose page hasn't arrived has none.
labels_on_screen() {
  local top bottom; read -r top bottom <<<"$(grid_span)"
  ad snapshot --app Querybook --include-bounds | jq --argjson t "$top" --argjson b "$bottom" \
    '[.. | objects | select(.role == "statictext" and (.name // "" | startswith("item-"))
       and (.bounds.y | type) == "number" and .bounds.y >= $t and .bounds.y + .bounds.height <= $b)] | length'
}
# filled "what": within about 3 s every row on screen shows its label (slack: status bar, a cut-off last row).
filled() {
  local top bottom want got=0; read -r top bottom <<<"$(grid_span)"
  want=$(( (bottom - top) / 28 - 3 ))
  for _ in $(seq 8); do got=$(labels_on_screen); [ "$got" -ge "$want" ] && break; sleep 0.4; done
  [ "$got" -ge "$want" ] && check "$1" ok ok || check "$1" "$got rows with text" "$want or more"
}
big_filter() { filter_field "$1"; }   # big's columns: 0 id, 1 label, 2 kind, 3 num
to_label_column() { focus_grid; key right; }   # from no selection, → lands on column 1

row big; see "big lists its 300000 rows" "300000 rows" 15000
close_inspector
filled "the first screen of a 300000-row table is filled"
to_label_column; key cmd+down; see "⌘↓ shows its last row" item-300000
filled "…and every row around it"
key cmd+up; see "⌘↑ shows its first row" item-000001

# Two filters: kind contains beta, num >= 50.
want=$(q "select count(*) from big where kind like '%beta%' and num >= 50")
last=$(q "select label from big where kind like '%beta%' and num >= 50 order by id desc limit 1")
set_filter "$(big_filter 2)" beta
filter_sees "two filters on a big table: the count matches" "$(big_filter 3)" ">=50" "$want rows"
to_label_column; key cmd+down; see "with two filters, ⌘↓ shows the last match" "$last"
filled "…and every row around it"
# A fast fling up with the mouse wheel: whatever lands on screen fills in.
read -r top bottom <<<"$(grid_span)"
wx=$(ad list-windows --app Querybook | jq -r '.data[0].bounds | .x + .width / 3 | round')
front; for _ in 1 2 3 4 5 6; do ad --headed mouse-wheel --x "$wx" --y "$(( (top + bottom) / 2 ))" --dy 150 >/dev/null; done
filled "after a mouse-wheel fling with two filters, the rows on screen fill in"

# Filtering while scrolled to the end: the few matches show, from the top.
set_filter "$(big_filter 2)" ""; set_filter "$(big_filter 3)" ""; wait_text "300000 rows"
to_label_column; key cmd+down; wait_text item-300000
filter_sees "filtering at the end of a big table shows the matches" "$(big_filter 1)" "item-00012" "10 rows"
see "…from the first one" item-000120
set_filter "$(big_filter 1)" ""; wait_text "300000 rows"

# A tab shown again (it was display:none) keeps its rows.
to_label_column; key cmd+down; wait_text item-300000
row customers; wait_text grace@example.com
row big; see "switching tabs and back keeps big's rows" item-300000
filled "…all of them filled"

# A taller window fills the new space at the bottom.
read -r ww wh <<<"$(ad list-windows --app Querybook | jq -r '.data[0].bounds | "\(.width | round) \(.height | round)"')"
ad resize-window --app Querybook --width "$ww" --height "$((wh + 240))" >/dev/null; sleep 0.8
filled "a taller window fills the rows at its bottom"
ad resize-window --app Querybook --width "$ww" --height "$wh" >/dev/null; sleep 0.5

# Sorting while at the end starts at the top of the sorted rows (num 0: ids 100, 200, …).
# Click num's header until $1 shows: a physical click now and then goes missing, and the next
# sort shows within a second, so a second click after 3 s can't skip one.
sort_num() { for _ in 1 2; do tap "$(ref statictext num --exact)"; wait_text "$1" 3000 && return 0; done; return 1; }
sort_num item-000100; see "a sort at the end of the table shows its first row" item-000100
sort_num item-000099; sort_num item-000001   # descending (num 99 first), then unsorted

# An edit far down keeps the grid there (only a filter or sort goes back to the top).
to_label_column; key cmd+down; wait_text item-300000; key return
focused_is item-300000 && type_cell "edited-last"; key return
see "an edit at the end of a big table keeps it in view" edited-last
check "…and waits for Write Changes" "$(q 'select label from big where id = 300000')" item-300000
click button Revert; see "Revert brings the label back" item-300000

# A view has no row key: it still pages with LIMIT/OFFSET.
row big_v; see "a big view lists its rows" "42857 rows" 15000
to_label_column; key cmd+down; see "…and pages to its last one" item-299999
filled "…with every row on screen filled"
row customers; wait_text grace@example.com   # the inspector checks below use its rows

# ── Cell inspector opens on click ──
close_inspector
check "the Inspector toggle closes it" "$(inspector)" false
tap_text grace@example.com
see "clicking a cell opens the inspector on its value" "17 chars"
close_inspector
tap_text grace@example.com
see "clicking a cell again reopens it" "17 chars"
key up; see "arrow keys move the inspector with the selection" "15 chars"   # ada@example.com
tap_text ada@example.com --count 2
focused_is ada@example.com && check "double-click still edits the cell inline" ok ok || check "double-click still edits the cell inline" "no editor" "editor"
key escape; sleep 0.5
check "Esc leaves the value unchanged" "$(q 'select email from customers where id=1')" "ada@example.com"
close_inspector
tap_text 2 && sleep 0.8 &&   # row 2's number in the gutter (it precedes the id cell "2")
  check "selecting a whole row doesn't open it" "$(inspector) $(ad find --app Querybook --role statictext --text '1 selected' | jq -r '.data.matches | length > 0')" "false true"
key escape
run_sql "select * from orders"; wait_text 250.0
tap_text 250.0
see "clicking a SQL result cell opens the inspector" "5 chars"
check "the SQL result inspector is read-only (no Apply)" "$(ad find --app Querybook --role button --text Apply | jq -r '.data.matches | length')" 0

# ── Close with unsaved changes ──
row orders; wait_text 250.0
click button Row --state disabled=false; wait_text "Unsaved changes"
click button Close --exact; sleep 1
ad find --app Querybook --surface sheet --role button --text "Don't Save" | jq -r '.data.matches[0].ref_id' | xargs agent-desktop click >/dev/null 2>&1
sleep 1.5
check "Don't Save closes without writing" "$(pgrep -xq querybook && echo open || echo closed) $(q 'select count(*) from orders')" "closed 3"

# ── Any extension: File › Open, Finder, Open With ──
windows() { ad list-windows --app Querybook | jq -r '[.data[].title] | join(",")'; }
open_db
# The Open panel's UI runs out of process, so posted keys (⌘⇧G) don't reach it. Start it in $DIR
# instead (it opens in the folder last used: a bookmark in the app's defaults, put back on exit)
# and press the file's row through accessibility, which opens it.
printf '%s\n' 'import Foundation' \
  'print(try! URL(fileURLWithPath: CommandLine.arguments[1]).bookmarkData().map { String(format: "%02x", $0) }.joined())' >"$DIR/bookmark.swift"
defaults write $PREFS NSOSPLastRootDirectory -data "$(swift "$DIR/bookmark.swift" "$DIR" 2>/dev/null)"
key cmd+o                                      # the Open panel, unfiltered
for _ in $(seq 30); do   # the panel's service can take a while to start
  r=$(ad snapshot --app Querybook --surface sheet | jq -r 'first(.. | objects | select(.ref_id and any(.children[]?; .value == "shop.Shoplog")) | .ref_id) // empty')
  [ -n "$r" ] && break; sleep 0.5
done
if [ -n "$r" ]; then
  ad click "$r" >/dev/null   # can report a failure though it opened the file: the panel closes under it
else
  echo "  (shop.Shoplog isn't listed in the Open panel; windows: $(windows))"
  ad find --app Querybook --surface sheet --role button --name Cancel | jq -r '.data.matches[0].ref_id' | xargs agent-desktop click >/dev/null 2>&1
fi
for _ in 1 2 3 4 5 6 7 8 9 10; do [[ $(windows) == *shop.Shoplog* ]] && break; sleep 0.5; done
check "File › Open opens a .Shoplog database" "$(windows | tr ',' '\n' | grep -c '^shop.Shoplog$')" 1
if [ -f "$ORDERS" ]; then
  open -a "$APP" "$ORDERS"; wait_text "Unlock shop.Orders" 15000
  type_into "$(ref textfield '' --state secure)" "$KEY"; key return
  # The Unlock dialog itself mentions "SQLCipher 4", so wait for it to close first.
  wait_gone "Unlock shop.Orders" && wait_text "SQLCipher 4" &&
    check "an encrypted .Orders from Finder unlocks with its key" ok ok ||
    check "an encrypted .Orders from Finder unlocks with its key" "still locked" "unlocked"
else
  echo "  (no sqlcipher CLI: skipped the encrypted .Orders)"
fi
key cmd+n; sleep 1.5                           # New still suggests database.db
check "New still suggests database.db" "$(ad find --app Querybook --role textfield --text database.db | jq -r '.data.matches | length > 0')" true
# Esc can't reach the out-of-process panel either.
ad find --app Querybook --surface sheet --role button --name Cancel | jq -r '.data.matches[0].ref_id' | xargs agent-desktop click >/dev/null 2>&1
types=$(plutil -extract CFBundleDocumentTypes json -o - "$APP/Contents/Info.plist")
check "Info.plist: Querybook can open any data file, as an alternate app" \
  "$(jq -r '[.[] | select(.LSItemContentTypes == ["public.data"]) | .LSHandlerRank] | join(",")' <<<"$types")" "Alternate"
check "Info.plist: the SQLite extensions are still declared" \
  "$(jq -r '[.[] | .CFBundleTypeExtensions // empty | join(",")] | join(";")' <<<"$types")" "db,db3,sqlite,sqlite3,sqlcipher"
# What macOS registered for this bundle (open -a registered it). Not NSWorkspace's app list for a
# file: it leaves out every wildcard claim, DB Browser's "*" included, and lists only extension claims
# and the user's own Open With choices.
LSR=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
check "Launch Services registered Querybook for any data file" \
  "$("$LSR" -dump 2>/dev/null | awk -v p=" $APP (" 'index($0, "path:") == 1 && index($0, p) {f = 1} f && /^claimed UTIs:/ {print ($0 ~ /public\.data/); exit}')" 1

# ── Dock: recent databases ──
# Querybook's Dock item: the last one (a pinned copy that isn't running comes first).
dock_item() { ad find --app Dock --role dockitem --name Querybook | jq -r '.data.matches[-1].ref_id // empty'; }
# The names in the Dock icon's menu: the app's recent documents, then its open windows (titled by file name).
dock_menu() {
  local r; r=$(dock_item); [ -n "$r" ] || return
  ad right-click "$r" >/dev/null; sleep 0.6
  ad snapshot --app Dock | jq -r '.. | objects | select(.role == "menuitem") | .name // empty'
  ad --headed press escape >/dev/null
}
# Does the menu list $1 as a recent document, apart from an open window of that name? Asked a few
# times: the list updates asynchronously.
dock_lists() {
  for _ in 1 2 3 4 5; do
    [ $(($(dock_menu | grep -cxF "$1") - $(windows | tr ',' '\n' | grep -cxF "$1"))) -gt 0 ] && { echo true; return; }
    sleep 1
  done
  echo false
}
# Pick $1 in the Dock icon's menu, with a physical click: an accessibility press on its item goes stale.
dock_pick() {
  local r xy
  for _ in 1 2 3; do
    r=$(dock_item); [ -n "$r" ] && ad right-click "$r" >/dev/null; sleep 0.6
    xy=$(ad snapshot --app Dock --include-bounds | jq -r --arg n "$1" \
      'first(.. | objects | select(.role == "menuitem" and .name == $n and .bounds.width > 0) | "\(.bounds.x + 40 | round),\(.bounds.y + .bounds.height / 2 | round)") // empty')
    [ -n "$xy" ] && { ad --headed mouse-click --xy="$xy" >/dev/null; return 0; }
    ad --headed press escape >/dev/null; sleep 0.5
  done
  echo "  (the Dock's menu doesn't list $1)"
}
wait_window() { for _ in $(seq 20); do [[ ,$(windows), == *,$1,* ]] && return 0; sleep 0.5; done; return 1; }
# Copies named for this run: the Dock remembers names from earlier runs.
id=${DIR##*.}; DOCKDB=$DIR/dock-$id.db
cp "$SHOPLOG" "$DOCKDB"
open -a "$APP" "$DOCKDB"; wait_window "dock-$id.db"
check "the Dock icon's menu lists a database once it's open" "$(dock_lists "dock-$id.db")" true
if [ -f "$ORDERS" ]; then
  DOCKENC=$DIR/dock-$id.Orders; cp "$ORDERS" "$DOCKENC"
  open -a "$APP" "$DOCKENC"; wait_text "Unlock dock-$id.Orders" 15000
  check "…not an encrypted one still waiting at the Unlock prompt" "$(dock_lists "dock-$id.Orders")" false
  type_into "$(ref textfield '' --state secure)" "$KEY"; key return
  wait_gone "Unlock dock-$id.Orders"
  check "…and lists it once unlocked" "$(dock_lists "dock-$id.Orders")" true
fi
# Picking it in the Dock's menu opens it again, the way Finder does (RunEvent::Opened).
ad --headed focus-window --app Querybook --title "dock-$id.db" >/dev/null; key cmd+w
for _ in $(seq 10); do [[ ,$(windows), != *,dock-$id.db,* ]] && break; sleep 0.5; done
dock_pick "dock-$id.db"
check "picking it in the Dock's menu opens it" "$(wait_window "dock-$id.db" && echo open || echo "not open")" open
quit

# ── Encryption ──
open_db; click button Encryption
pw=($(ad find --app Querybook --role textfield --state secure | jq -r '.data.matches[].ref_id'))
check "encrypting a plain database asks for no current password" "${#pw[@]}" 2
type_into "${pw[0]:-}" "$KEY"; type_into "${pw[1]:-}" "$KEY"
# The dialog itself reads "Encryption settings: SQLCipher 4 defaults", so wait for it to close first.
click button Encrypt --exact; wait_gone "Encryption settings"; wait_text "SQLCipher 4" 15000
check "encrypt: plain sqlite3 can't read it" "$(q 'select 1' | grep -c 'not a database')" "1"
if command -v sqlcipher >/dev/null; then
  check "encrypt: sqlcipher CLI reads it" "$(printf "PRAGMA key='%s';\nselect name from customers where id=1;\n" "$KEY" | sqlcipher "$DB" | tail -1)" "Ada Lovelace"
fi
quit; open_db Unlock
type_into "$(ref textfield '' --state secure)" "wrong"; key return
see "wrong key is refused" "Wrong password or key"
ad focus "$(ref textfield '' --state secure)" >/dev/null; key cmd+a; key delete
type_into "$(ref textfield '' --state secure)" "$KEY"; key return
wait_gone "Encryption settings"; wait_text "SQLCipher 4"; row customers; see "right key unlocks" "Ada Lovelace"

# Change key: the current password comes first.
click button Encryption; sleep 0.5
pw=($(ad find --app Querybook --role textfield --state secure | jq -r '.data.matches[].ref_id'))
check "changing the key asks for the current password" "${#pw[@]}" 3
type_into "${pw[0]:-}" "wrong"; type_into "${pw[1]:-}" "$KEY2"; type_into "${pw[2]:-}" "$KEY2"
click button "Change key" --exact
see "a wrong current password is refused" "The current password is wrong"
command -v sqlcipher >/dev/null && check "…and the key is unchanged" "$(qk "$KEY")" "Ada Lovelace"
ad focus "${pw[0]:-}" >/dev/null; key cmd+a; key delete; type_into "${pw[0]:-}" "$KEY"
click button "Change key" --exact
see "the right current password changes the key" "encrypted with the new key" 15000
command -v sqlcipher >/dev/null &&
  check "change key: the new key opens it, the old one doesn't" "$(qk "$KEY2") / $(qk "$KEY" | grep -c 'not a database')" "Ada Lovelace / 1"

# Remove encryption: refused without the current password.
click button Encryption; click button "Remove encryption"
see "removing without the current password is refused" "The current password is wrong"
check "…and the file stays encrypted" "$(q 'select 1' | grep -c 'not a database')" "1"
type_into "$(ref textfield '' --state secure)" "$KEY2"   # the first field is the current password
click button "Remove encryption"
wait_text "Not encrypted" 15000 || {   # a key lost in typing gets the same refusal: type it once more
  echo "  (still encrypted: typing the current password again)"
  f=$(ref textfield '' --state secure); ad focus "$f" >/dev/null; key cmd+a; key delete; type_into "$f" "$KEY2"
  click button "Remove encryption"; wait_text "Not encrypted" 15000; }
check "remove encryption" "$(head -c 15 "$DB") $(q 'pragma integrity_check')" "SQLite format 3 ok"
quit

# ── Saved passwords ──
TEAMPASS=e2e-team-pass-44
if [ -f "$ORDERS" ]; then
  open_db
  key cmd+,; click button "Saved Passwords…"
  see "Settings › Saved Passwords… opens the list" "No saved passwords yet"
  add_password() {   # name, keywords, password
    click button "Add Password"; wait_text "Add a password"
    type_into "$(ref textfield Orders)" "$1"   # the Name field (its placeholder; Keywords' comes second)
    type_into "$(ref textfield 'Orders, Shoplog')" "$2"
    type_into "$(ref textfield '' --state secure)" "$3"
    click button Save --exact
  }
  add_password E2E "Orders, Shoplog" "$KEY"
  see "…Add Password saves one" "Saved “E2E”"
  check "…to passwords.json, with its keywords" "$(jq -r '.entries[0] | .name + " " + (.keywords | join(","))' "$PWFILE" 2>/dev/null)" "E2E Orders,Shoplog"
  check "…readable only by the user" "$(stat -f %Lp "$PWFILE" 2>/dev/null)" 600
  add_password Wrong mismatch "$KEY2"
  see "…a second one" "Saved “Wrong”"
  check "the list never shows a password" "$(ad snapshot --app Querybook | grep -cF -e "$KEY" -e "$KEY2")" 0

  # Export: the Save panel's own button (posted keys don't reach the out-of-process panel).
  click button "Export…"
  for _ in $(seq 30); do
    r=$(ad find --app Querybook --surface sheet --role button --name Save | jq -r '.data.matches[0].ref_id // empty')
    [ -n "$r" ] && break; sleep 0.5
  done
  [ -n "$r" ] && ad click "$r" >/dev/null
  wait_text "Passwords exported to" 10000
  out=$(first_value "Passwords exported to" | sed -E 's/^Passwords exported to (.*)\. The file isn.t encrypted.*$/\1/')
  check "Export… writes the list as JSON" "$(jq -r '"\(.version) \(.entries | length)"' "$out" 2>/dev/null)" "1 2"
  [ -f "$out" ] && [[ $out != $DIR/* ]] && rm -f "$out"   # the panel may have started outside $DIR

  # Import merges by name: E2E gains a keyword, Team is added.
  printf '{"version":1,"entries":[{"name":"e2e","key":{"mode":"Passphrase","value":"%s"},"keywords":["teamkw"]},{"name":"Team","key":{"mode":"Passphrase","value":"%s"},"keywords":["teamfile"]}]}' \
    "$KEY" "$TEAMPASS" >"$DIR/team-passwords.json"
  click button "Import…"
  for _ in $(seq 30); do   # the Open panel starts in $DIR (the bookmark set above)
    r=$(ad snapshot --app Querybook --surface sheet | jq -r 'first(.. | objects | select(.ref_id and any(.children[]?; .value == "team-passwords.json")) | .ref_id) // empty')
    [ -n "$r" ] && break; sleep 0.5
  done
  if [ -n "$r" ]; then ad click "$r" >/dev/null; else echo "  (team-passwords.json isn't listed in the Open panel)"; fi
  see "Import… merges a team file" "Imported: 1 new, 1 updated."
  check "…by name, keeping the keywords" \
    "$(jq -r '[.entries[] | .name + ":" + (.keywords | join(","))] | join(" ")' "$PWFILE" 2>/dev/null)" "E2E:Orders,Shoplog,teamkw Wrong:mismatch Team:teamfile"
  key escape
  quit

  # A keyword in the extension opens the file with no Unlock dialog.
  cp "$ORDERS" "$DIR/pw-1.Orders"
  open -a "$APP" "$DIR/pw-1.Orders"
  see "a saved password whose keyword is in the name opens the file" "Opened with the saved password “E2E”" 15000
  check "…without the Unlock dialog" "$(ad find --app Querybook --role statictext --text 'Unlock pw-1.Orders' | jq '.data.matches | length')" 0
  quit

  # No keyword matches: the Unlock dialog's menu fills the password; Save keeps it for .enc files.
  cp "$ORDERS" "$DIR/other.enc"
  open -a "$APP" "$DIR/other.enc"; wait_text "Unlock other.enc" 15000
  click combobox "Saved password"   # a <select>: clicking it opens a native menu of the entries
  for _ in $(seq 10); do
    r=$(ad find --app Querybook --role menuitem --text "E2E —" | jq -r '.data.matches[0].ref_id // empty')
    [ -n "$r" ] && break; sleep 0.4
  done
  if [ -n "$r" ]; then ad click "$r" >/dev/null; else echo "  (no E2E item in the saved-password menu)"; fi
  picked=; for _ in $(seq 10); do   # WebKit's accessibility tree catches up after the menu closes
    picked=$(ad find --app Querybook --role combobox --name 'Saved password' | jq -r '.data.matches[0].value')
    [ "$picked" == "E2E — Orders, Shoplog, teamkw" ] && break; sleep 0.4
  done
  check "…picking it fills the dialog" "$picked" "E2E — Orders, Shoplog, teamkw"
  click checkbox "Save this password for .enc files"
  # Return in the password field submits; a button named Open would also match the toolbar's, behind the dialog.
  ad focus "$(ref textfield '' --state secure)" >/dev/null; key return
  wait_gone "Unlock other.enc" && wait_text "SQLCipher 4" &&
    check "the Unlock dialog's saved-password menu unlocks it" ok ok ||
    check "the Unlock dialog's saved-password menu unlocks it" "still locked" "unlocked"
  see "…and Save this password keeps it" "Saved the password for .enc files."
  check "…on the entry that holds it" "$(jq -r '.entries[] | select(.name == "E2E") | .keywords | join(",")' "$PWFILE" 2>/dev/null)" "Orders,Shoplog,teamkw,enc"
  quit
  cp "$ORDERS" "$DIR/again.enc"
  open -a "$APP" "$DIR/again.enc"
  see "…so the next .enc file opens by itself" "Opened with the saved password “E2E”" 15000
  quit

  # A matching password that's wrong falls back to the dialog, saying so.
  cp "$ORDERS" "$DIR/mismatch.db"
  open -a "$APP" "$DIR/mismatch.db"; wait_text "Unlock mismatch.db" 15000
  see "a wrong saved password falls back to the Unlock dialog" "No saved password opened this file."
  type_into "$(ref textfield '' --state secure)" "$KEY"; key return
  wait_gone "Unlock mismatch.db" && check "…where typing the key still opens it" ok ok ||
    check "…where typing the key still opens it" "still locked" "unlocked"
  quit
else
  echo "  (no sqlcipher CLI: skipped saved passwords)"
fi

# ── Help, Settings, About, updates ──
# The update answer lives in the app's own config folder: keep the user's.
UPREFS="$HOME/Library/Application Support/com.kevalthumar.querybook/updater.json"
[ -f "$UPREFS" ] && mv "$UPREFS" "$DIR/updater.json.saved"
restore_prefs() { if [ -f "$DIR/updater.json.saved" ]; then mv "$DIR/updater.json.saved" "$UPREFS"; else rm -f "$UPREFS"; fi; }
trap "$(trap -p EXIT | sed -E "s/^trap -- '(.*)' EXIT$/\1/"); restore_prefs" EXIT
HELPDB=$DIR/help.db
sqlite3 "$HELPDB" "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT); INSERT INTO notes VALUES (1, 'private-note-text');"
open -a "$APP" "$HELPDB"; wait_text notes 15000
see "first launch asks once whether to check for updates" "Check for updates automatically?" 15000
click button "Don't Check" --exact
check "…Don't Check answers it" "$(wait_gone 'Check for updates automatically?' && echo gone || echo 'still there')" gone
check "…and the answer is saved" "$(jq -r .auto_check "$UPREFS" 2>/dev/null)" false
click button Help --exact
see "the Help button opens its menu" "Crash Reports…"
click button "Check for Updates…"
answered=no
for _ in $(seq 15); do
  for t in "newest version" "Couldn't check for updates" "is available"; do wait_text "$t" 700 && answered=yes && break 2; done
done
check "a manual update check answers" "$answered" yes
key escape
click button Help --exact; click button "Keyboard Shortcuts"
see "…Keyboard Shortcuts lists the shortcuts" "Write changes (when there are any)"
key escape
key cmd+/; see "⌘/ opens Keyboard Shortcuts" "Format SQL"; key escape
key cmd+,; see "⌘, opens Settings" "Appearance"
see "…with the automatic update switch" "Check for updates automatically"; key escape
click button Help --exact; click button "About Querybook"
see "About shows the version" "Version 1."; key escape
quit

# ── A blank window: the watchdog offers Reload, which keeps pending changes ──
# Through open, like a user's launch: a binary started from the shell isn't made the active app, and
# keys then go to whatever is in front. The watchdog waits 20 s in release builds.
open -a "$APP" --env QUERYBOOK_E2E_NO_READY=1 "$HELPDB"
wait_text notes 15000
run_sql "INSERT INTO notes (body) VALUES ('pending-before-reload')"
see "a change is pending before the reload" "Unsaved changes"
see "a window that never reports ready gets the watchdog dialog" "didn't finish loading" 40000
click button "Reload Window" --exact
see "…Reload Window brings the window back with its changes still pending" "Unsaved changes" 20000
check "…and nothing was written" "$(sqlite3 "$HELPDB" "select count(*) from notes where body='pending-before-reload'")" 0
# It fires again after the reload; Close Window goes through the close prompt.
wait_text "didn't finish loading" 40000; click button "Close Window" --exact
asked=$(wait_text "Don't Save" 10000 && echo asked || echo "no prompt"); click button "Don't Save" --exact
for _ in $(seq 20); do pgrep -xq querybook || break; sleep 0.5; done
check "…Close Window asks about the change, and Don't Save closes it" "$asked $(pgrep -xq querybook && echo running || echo closed)" "asked closed"

# ── A crash: the next launch offers the report ──
QUERYBOOK_E2E_CRASH=backend "$APP/Contents/MacOS/querybook" "$HELPDB" >/dev/null 2>&1 &
for _ in $(seq 30); do pgrep -xq querybook && break; sleep 0.3; done   # started (a check before exec would pass falsely)
for _ in $(seq 40); do pgrep -xq querybook || break; sleep 0.3; done
check "the test crash ends the app" "$(pgrep -xq querybook && echo running || echo ended)" ended
# macOS's own "quit unexpectedly" reporter may come up too; close it.
ad close-app "Problem Reporter" >/dev/null 2>&1
open -a "$APP" "$HELPDB"; wait_text notes 15000
see "the next launch says Querybook quit unexpectedly" "Querybook quit unexpectedly" 15000
click button "View Report" --exact
see "…View Report shows the crash" "E2E test crash" 10000
printf '' | pbcopy; click button Copy; sleep 0.8
check "…Copy puts the whole report on the clipboard" "$(pbpaste | grep -c -e 'Kind: BackendPanic' -e 'Backtrace:')" 2
key escape
quit

# Nothing private in the logs folder: no paths, passwords, or data from the databases.
LOGS="$HOME/Library/Logs/com.kevalthumar.querybook"
leaks=$(grep -rlF -e "$DIR" -e "$KEY" -e "$KEY2" -e "$TEAMPASS" -e private-note-text -e pending-before-reload "$LOGS" 2>/dev/null | tr '\n' ' ')
check "crash reports and the log hold no paths, keys or data" "$leaks" ""
echo; [ "$FAILS" -eq 0 ] && echo "All checks passed." || { echo "$FAILS check(s) failed."; exit 1; }
