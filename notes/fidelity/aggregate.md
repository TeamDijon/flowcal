# Fidelity: Count, Sum, Liquid filters, conditions, time zones (wave 4b)

| Task / feature | Row | Source | Kit |
|---|---|---|---|
| count (ACTION) | `listpath` → `count`, the list's length (a connection's nodes); a path through a list of lists (`getProductData.variants`) is **not covered** (it counted 0; Flow's answer is not seen [I], stress 11-23 l5 L3; kit stress-search.json `stress-search-s14-count-sum`); Count and Sum read the Get data list, so they follow the search's rows (resources.md § Get data); step input `{ list: [the items] }`, output the number | the action [doc help.shopify.com .../actions/count]; id, field, Int! [V tasks.json, wave 2's refresh]; input and output [V wave 6 runs/agg.stepruns.json] | aggregate.json; wave6-runs.json `wave6-count-and-sum` |
| sum (ACTION) | `numberpath` → `sum`, through lists (`order.lineItems.quantity`); numeric texts and MoneyV2 `{ amount }` count; another value fails the step; step input `{ list: [the values] }`; the trace output a whole number when it is one (50), the env a float (`{{ sum }}` "50.0", `{{ sum \| floor }}` "50") | [doc .../actions/sum]; id, field, Float! [V tasks.json, wave 2's refresh]; input, output, printing [V wave 6 runs/agg.stepruns.json]; what fails [I] | aggregate.json; wave6-runs.json `wave6-count-and-sum` |
| Liquid standard filters | see not-covered.md; Ruby semantics | [doc shopify.github.io/liquid/filters]; `size`, `date_plus` with seconds or ISO durations [doc .../reference/variables] | liquid unit tests |
| date_in_timezone | `{{ x \| date_in_timezone: "%Y-%m-%d", shop.ianaTimezone }}`: the time on the zone's clock, `%z` its offset | the batch action's default name uses it [doc .../find-or-create-fulfillment-order-batch]; argument order [I] | analytics.json `schedule-tick-shop-zone-dst` |
| condition dates | two ISO dates or date-times compare as instants for `== != > < >= <=` | the editor's Date type [doc .../reference/conditions]; instants rather than texts [I] | aggregate.json `condition-dates-as-instants` |
| condition empty AND/OR | AND true, OR false | [doc .../reference/conditions] | unit |
| relative dates in a condition | not a feature the page documents: the second value may be dynamic (a variable) [doc]; Flowcal adds none | — | — |
| recurrence zones | DTSTART's TZID through tz.rs; days and longer on the zone's wall clock across DST; BYMONTHDAY | the editor's default zone is the shop's [doc .../triggers/scheduled-time]; RFC 5545 | analytics.json; recurrence/tz unit tests |
| Get data reading through filters | a field named in `\| map:` / `where:` / `sort:` is read (Flow returns only what the workflow reads) | [I: by the rule that Flow returns the fields read] | search.json |

Wave-2 probes: Count and Sum on the store with Log output (`{{ count }}`, `{{ sum }}`: is Sum `13.0` or `13`?); a
Scheduled time workflow at 09:00 Europe/Madrid exported (the TZID as the store writes it); `date_in_timezone`'s output
on the store; a search `created_at:>-2d` on Get data (lsf 0.3.0 ignores the term; the fixture store reads it).
