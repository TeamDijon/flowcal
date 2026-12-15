# Fidelity: wave 5 customer triggers (and order_risk_analyzed)

Customer triggers (`tasks/triggers/customers.rs`) and order_risk_analyzed (`tasks/triggers/orders.rs`). Kit:
`fixtures/conformance/wave5-customers.json` (`--only wave5-customers`). Sources: [V] seen on the store, [doc]
Shopify's documentation (Flow's trigger reference, help.shopify.com/en/manual/shopify-flow/reference/triggers/<name>,
and the Admin GraphQL reference 2026-10, shopify.dev/docs/api/admin-graphql/2026-10/mutations/<name>), [I] inferred.

Env keys: the catalogue's return fields in lower camel [V tasks.json 2026-11-22]; the step input is the return fields
as `<snake>_id` (a resource) or `<snake>` (a scalar) [V wave 2's rule, engine::trigger_trace]. A mutation whose answer
does not name the resource under the env key cannot cause the trigger in a scenario: fired directly (`{ trigger, id }`
or an event carrying the resource). Every row is [doc] or less: each has a probe for a later oracle run on a development store.

| Task | Row | Source | Kit |
|---|---|---|---|
| abandoned_checkout (0.2) | env `abandonment`, `customer`: the event's, or the abandonment loaded by id (`abandonment(id:)`) with `customer` reached from it in one query (orders.rs's `Rel`); fired directly (no Admin mutation creates an abandonment) | names [V tasks.json]; cause [doc: customer-abandons-checkout]; load [I] | wave5-abandoned-checkout-event (both) |
| customer_visit (0.2) | as abandoned_checkout (the abandonment of a browse session); an abandonment the store lacks fails step 1 "Missing resource for abandonment" [V wave 6 runs/trig-customer_visit, runs/trig-abandoned_checkout] (control.md) | [V tasks.json]; [doc: customer-left-online-store-without-making-a-purchase] | wave5-customer-visit-event (both) |
| customer_deleted (0.1) | env `customerId`, `customerLegacyResourceId` (the id's number as a string: UnsignedInt64 [doc]); resources.rs's `Deleted`, no store read; fired directly: customerDelete answers `deletedCustomerId`, not a customer [doc: customerDelete] | names [V tasks.json]; values [I] | wave5-customer-deleted-direct (both) |
| customer_disabled (0.1) | env `customer`, loaded with the fields read; fired directly (no Admin mutation of 2026-10 sets the account state) | [V tasks.json]; [doc: customer-account-disabled]; cause [I] | wave5-customer-disabled-direct (both) |
| customer_enabled (0.1) | as customer_disabled | [V tasks.json]; [doc: customer-account-enabled] | wave5-customer-enabled-direct (both) |
| customer_joined_segment (0.1) | config `segment_id` (required; a Segment GID [I]); env `customer` (event or by id) and `segment` (event, or loaded by the config's id); an event naming another segment: **not covered** (Flow does not run it [doc]; Flowcal cannot skip a run); membership not re-checked [I] | field, names [V tasks.json]; [doc: customer-joined-segment] | wave5-customer-joined-segment-direct (both), -other-segment (both) |
| customer_left_segment (0.1) | as joined | [V tasks.json]; [doc: customer-left-segment] | wave5-customer-left-segment-direct (both) |
| customer_subscribed_email (0.1) | env `customer`, `apiClientId`, `subscriberType`, `emailSubscriptionMethod` (scalars from the event; null by id [I]; a null param stays in the step input, `"api_client_id": null` [V wave 6 runs/trig-customer_subscribed_email]); caused by customerEmailMarketingConsentUpdate only when its `input.emailMarketingConsent.marketingState` is SUBSCRIBED (`Handler::fires`) | names [V tasks.json]; mutation [doc: customerEmailMarketingConsentUpdate]; enum values [I] | wave5-customer-subscribed-email-event (both), -by-mutation (lsf), wave5-customer-unsubscribed-email-no-run (lsf) |
| customer_payment_method_revoke (1) | env `customerPaymentMethod`; a method the store lacks fails step 1 "Missing resource for customerPaymentMethod" [V wave 6 runs/trig-customer_payment_method_revoke] (control.md); fired directly: customerPaymentMethodRevoke answers `revokedCustomerPaymentMethodId` [doc] | [V tasks.json] | wave5-customer-payment-method-revoke-event (both) |
| customer_payment_method_update (1) | env `customerPaymentMethod`; caused by customerPaymentMethodCreditCardUpdate, customerPaymentMethodPaypalBillingAgreementUpdate (answer `customerPaymentMethod`) | [V tasks.json]; mutations [doc] | wave5-customer-payment-method-update-event (both) |
| order_risk_analyzed (0.1) | env `order` (event or by id) and `orderRiskLevel` (String!): the event's when it gives one; by id without one, the highest `riskLevel` of the order's `risk.assessments` (HIGH > MEDIUM > LOW > NONE), null when it has none (tasks/triggers/orders.rs `RiskAnalyzed`, stout-fjord-q4m1 round 3; it was null by id, so the library's Cancel high-risk orders never ran, S22); fired directly, no cause: "only Shopify's own assessments invoke it", so an app's orderRiskAssessmentCreate does not [doc] | names [V tasks.json]; the level HIGH carried [V wave 6 trig-order_risk_analyzed.stepruns.json]; [doc https://help.shopify.com/en/manual/shopify-flow/reference/triggers/order-risk-analyzed: names no values]; the highest-assessment rule [I] (probe P16) | wave5-order-risk-analyzed-by-id (both); stress-round3.json `stress-risk-level-from-assessments` (fixture), `-lsf` (lsf), `stress-risk-level-given-wins` |

## Probes (a later oracle run on a development store)

- abandoned_checkout, customer_visit: leave a checkout / a browse session with a known customer; read the run's
  trigger stepRun (input keys, output env).
- customer_deleted: delete a customer; check `customerLegacyResourceId` is a string and the input keys.
- customer_disabled / customer_enabled: disable then re-enable a customer account from the admin; read the runs.
- customer_joined_segment / customer_left_segment: save a workflow and read its `segment_id` value (a GID or a bare
  id); tag a customer into and out of the segment; read the trigger stepRun (segment fields present).
- customer_subscribed_email: run customerEmailMarketingConsentUpdate SUBSCRIBED, then UNSUBSCRIBED; read the run (and
  that the second gives none) and the values of subscriberType, emailSubscriptionMethod, apiClientId.
- customer_payment_method_revoke / _update: on a store with a vaulted card, revoke / update it; read the runs.
- order_risk_analyzed: create a test order and an orderRiskAssessmentCreate; read the run's `orderRiskLevel`.
