# The `not covered` sweep (wave 4b, 2026-11-22)

Every `not_covered(...)` left in the crate, by what it guards. `not covered` means Flowcal stopped at its own edge
and says so (a step fails with `notCovered: true`); a refusal Flow itself makes is an error, not this.
`grep -rn "not_covered(" crates/flowcal/src` lists them; this file says why each stays.

## Closed in this wave

| Where | Was | Now |
|---|---|---|
| liquid.rs `filter` | every filter beyond the first set | the standard Liquid filters (size, floor, ceil, round, abs, at_least, at_most, modulo, split, slice, truncate, truncatewords, escape, escape_once, url_encode, url_decode, newline_to_br, strip_html, strip_newlines, replace_first, remove_first, uniq, sort, sort_natural, reverse, compact, map, where, concat, base64_encode, base64_decode) and Flow's `date_in_timezone`; `date_plus`/`date_minus` take integer seconds and ISO 8601 durations [doc] |
| liquid.rs `strftime` | %C %D %F %T %R %r %c %x %X %h %k %l %P %u %w %L %n %t | Ruby's meaning (%C %D %F %T %R %r %u %w %L %k %l %P %j %s seen [V wave 6, runs/liq-dates.stepruns.json]); %z/%Z in `date_in_timezone` give the zone's offset and name. Since stout-fjord-q4m1: flags, widths, `%:z`, `%U %W %V %G %g`, and an unknown directive printed as written, not "not covered" [V stress 11-23, fixtures/stress/l2-liquid/runs/s2.stepruns.json step 2] (control.md) |
| liquid.rs `.size`, `[0]`, a list output, a filter in a condition operand | not covered | errors: Flow Liquid refuses them [doc .../reference/variables]. Since stout-fjord-q4m1 a list of texts prints glued, as the store does [V stress 11-23, fixtures/stress/l2-liquid/runs/s3.stepruns.json step 9] (control.md) |
| liquid.rs tags `cycle`, `increment`, `decrement`, `liquid`, `echo`, `{% # %}`, `tablerow`, `render` (stout-fjord-q4m1) | not covered | Ruby Liquid's behaviour; `render` fails the run with the store's text [V stress 11-23, l2-liquid runs/s1c.stepruns.json steps 9-12, runs/s1e.stepruns.json] (control.md) |
| liquid.rs filters `remove_last`, `replace_last`, `sum`, `find`, `reject`, `has`, `base64_url_safe_encode`/`_decode`, `default … allow_false:` (stout-fjord-q4m1) | not covered (allow_false: a snake_case variable) | written [V stress 11-23, l2-liquid runs/s1c.stepruns.json steps 2-7, 14, runs/s3.stepruns.json step 7]; `sum` of a decimal text stays not covered (BigDecimal's printing not read) |
| liquid.rs filters `pluralize`, `handleize`, `money`, `camelize` (stout-fjord-q4m1) | not covered | an error `Liquid error: unknown filter '<name>'`, the store's save text [V stress 11-23, l2-liquid s1b save]; Flowcal's validate does not refuse them yet (l2 M6) |
| recurrence.rs time zones | anything but UTC | the IANA zones of tz.rs (EU, US/Canada, AU, NZ rules; fixed offsets; Etc/GMT±N), BYMONTHDAY |
| condition.rs empty AND/OR | not covered | AND true, OR false [doc .../reference/conditions] |
| condition.rs no condition | not covered | an error, and CONDITION_INVALID in validate |
| store.rs search | OR, `-term` | OR groups, `-term`, `NOT term`, relative dates (`-2d`, `today`) [I]; sort keys PROCESSED_AT, EMAIL, NUMBER, RELEVANCE (as ID) |
| runcode.rs input arguments | any argument | `first`/`last` on lists, `metafields(namespace:, keys:)` [I] |
| runcode.rs no `type Output` | not covered | an error (Run code requires it) |
| tasks | Count, Sum absent | handlers (in the catalogue since wave 2's refresh) |

## Kept, with why

| Where | Guards | Why it stays |
|---|---|---|
| store.rs (mutation, query field, field update, search kind, grouping, sort key) | the fixture store's model | lsf runs these (`--store lsf:<url>`); the fixture store models what the kit needs |
| lsf.rs (mutation not in lsf's schema, search kind) | lsf 0.3.0's Admin | lsf's rows, not Flowcal's |
| segment.rs (9 sites) | the segment language beyond customer fields (functions, other filters, dates it cannot read) | lsf evaluates segments itself; the fixture store's subset is listed in segment.rs |
| shopifyql.rs (11 sites) | ShopifyQL beyond the sales subset (other tables, TIMESERIES, COMPARE TO, functions) | lsf answers the sales schema; the rest needs the store's data model |
| recurrence.rs (8 sites) | RRULE parts beyond the editor's (BYHOUR, BYSETPOS, FREQ=SECONDLY, ...) | the editor offers days, weeks, months, a day of week or of month, an end [doc]; the rest is RFC 5545 no merchant can set |
| tz.rs | a zone outside the table | no tz database in the crate (no new dependency); the table holds the zones a shop is likely to use. Add a line for another |
| condition.rs parser and tree (13 sites) | readable-form syntax or tree nodes Flowcal has not seen | the readable form is Flow's own output: a parse failure is more likely Flowcal's gap than the merchant's error; each is a wave-2 probe if met |
| condition.rs `in?` without a JSON list, unknown operator | the same | as above |
| liquid.rs tags (`include` and any tag not written), for parameters other than limit/offset/reversed, filters in an `if` condition, snake_case names, keyword filter arguments other than `allow_false` | Flow Liquid's edges not read on the store | whether Flow accepts them is not documented; snake_case is a likely user error but the store's answer was not kept. `cycle`, `increment`, `decrement`, `liquid`, `echo`, `tablerow`, `render` were here until stout-fjord-q4m1: the store runs them [V stress 11-23, l2-liquid] |
| liquid.rs `filter` (blake3 beyond 1024 bytes, find_index and names the store's answer was not read for) | filters Flowcal does not have | blake3 works on the store [V stress 11-23, l2-liquid runs/s1c.stepruns.json step 8]; Flowcal hashes one chunk by hand (no crate), checked against the store's value and the spec's vectors, and leaves BLAKE3's chunk tree (longer inputs) not covered; an unknown name is never passed through; the four names the store refused are an error (above) |
| liquid.rs `date_plus`/`date_minus` (a unit Flowcal does not read, a fraction of a month or year) | `"3 mins"`, `"0.5 months"` | Flow reads `"3 dayz"` as days [V stress 11-23, l2-liquid runs/s2.stepruns.json step 9]; its exact unit rule was not read |
| liquid.rs `date` (Ruby `Time.parse` shapes) | a text that is not ISO 8601 (`Nov 19 2026`, an RFC 2822 date) prints unchanged | Ruby Liquid's `to_date` calls `Time.parse`, which reads many shapes; Flowcal reads ISO 8601, digits-only Unix seconds and `now`/`today` [V wave 6, runs/liq-nondates.stepruns.json]; a Float input prints unchanged [I] |
| liquid.rs `%Z` names | tzdata's abbreviation per zone of tz.rs | CET seen [V wave 6, runs/liq-zones.stepruns.json]; the others from tzdata [I]; a lettered name outside the table falls back to the numeric form |
| liquid.rs numbers | Ruby's Integer vs Float through BigDecimal | Integer and Float kept apart, Float#to_s printing (`50.0`, `1.0e+20`) [V wave 6, runs/liq-numbers.stepruns.json, runs/agg.stepruns.json]; division and modulo by zero are an error "Liquid error: divided by 0" [I: the store's text not read] |
| graphql.rs (4 sites) | Run code input syntax beyond selections and scalar arguments (variables, fragments, list arguments) | Flow's input query editor; probe if met |
| runcode.rs (other arguments, `__NOT_COVERED__` from the sandbox) | Run code's edges (Intl, Date) | QuickJS lacks Intl; Flow's sandbox forbids Date [doc] |
| fetch.rs max_root_records not an integer | Get data's field | the editor gives an integer; a text one is the merchant's error, the store's text unknown |
| outbox.rs HTTP with no response given | Send HTTP request | Flowcal never sends: a scenario's `http` must answer it |
| resources.rs metaobject_created of another type | the trigger's `type` filter | Flow does not run such a workflow; reported so a scenario sees why |
| tasks/mod.rs (`task`, a trigger's `run`) | an id the catalogue does not know, a trigger run as an action | not a Flow task: named by its id |
