# Fidelity: segments (`tasks/segments.rs`, `segment.rs`)

| Task | Row | Source | Kit |
|---|---|---|---|
| look_up_customer_segment_membership (ACTION v1) | Admin `customerSegmentMembership(customerId, segmentIds: [segment_id])` through `Store::query`; step input `{ customer_id, segment_id }`; output `{ isMember, segmentId }` under `lookUpCustomerInSegment` (the store's save refuses `lookupCustomerInSegment`); a blank customer_id takes the trigger's `customer.id`; no customer at all fails the step | input, output, env key [V wave 6 runs/seg.stepruns.json]; the API [doc help.shopify.com/en/manual/shopify-flow/reference/actions/look-up-customer-segment-membership]; return type SegmentMembership!, customer_id optional [V tasks.json 2026-11-22]; its fields `segmentId`, `isMember` [V lsf 0.3.0 schema]; the blank default [I] | segments.json (fixture, lsf); wave6-runs.json `wave6-segment-lookup` |
| (the fixture store's evaluator) | `segments: [{ id, name, query }]`; filters customer_tags, amount_spent, number_of_orders, email/sms_subscription_status, customer_countries, customer_added_date, customer_email_domain, customer_account_status; `= != > >= < <=`, CONTAINS, NOT CONTAINS, BETWEEN, IS [NOT] NULL, AND/OR/NOT, parentheses; dates absolute, `today`, `yesterday`, `-30d/w/m/y`, by UTC day | Shopify's segment query language [doc help.shopify.com .../customer-segmentation]; UTC rather than the shop's zone [I] | segments.json (fixture-only cases for the fields lsf's seed does not write) |
| (beyond the subset) | any other filter, a function filter (`products_purchased(...)`), another operator: `not covered: segment clause <x>` | lsf evaluates them (`--store lsf:<url>`) | segments.json `segment-clause-not-covered` |

Wave-2 probe: on the store, a customer_created workflow with this action and Log output `{{ lookupCustomerInSegment }}`
(the whole object: does Flow return more than segmentId and isMember?), and the step's input (is customer_id the
rendered id, or a `{value, default_value}` pair?).
