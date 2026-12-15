# Fidelity: selling plan and subscription triggers (wave 5)

`crates/flowcal/src/tasks/triggers/subscriptions.rs`. Kit: `fixtures/conformance/wave5-subscriptions.json` (`--only
wave5-subscriptions`). Sources: [V] seen on the store, [doc] Shopify's documentation, [I] inferred. Env keys and
types: the catalogue's return fields in lower camel [V tasks.json 2026-11-22]; step input: the params, a resource as
`<snake>_id` [V wave 2 rule]. Admin payloads: shopify.dev/docs/api/admin-graphql/2026-10/mutations/<name> [doc].

| Task | Row | Source | Kit |
|---|---|---|---|
| selling_plan_group_updated (1) | env `sellingPlanGroup`; caused by sellingPlanGroupUpdate (payload `sellingPlanGroup`) | [V tasks.json]; [doc] | wave5-selling-plan-group-updated-event (both), -by-mutation (lsf-only: the fixture store models no selling plans) |
| selling_plan_group_deleted (1) | env `sellingPlanGroupId` (the only return field; no legacy id); no store read; fired directly (sellingPlanGroupDelete answers `deletedSellingPlanGroupId`) | [V tasks.json]; [doc] | wave5-selling-plan-group-deleted-direct (both) |
| subscription_billing_attempt_success (1) | env `subscriptionBillingAttempt`, `order`, `subscriptionContract`; by id the attempt is the root, `order` and `subscriptionContract` read from it in one query (a `Rel`); fired directly or on an event (the outcome is asynchronous) | [V tasks.json]; fields [doc: SubscriptionBillingAttempt]; cause [I] | wave5-subscription-billing-attempt-success-event |
| subscription_billing_attempt_failure (1) | env `subscriptionBillingAttempt` (errorCode), `subscriptionContract`; as above | as above | wave5-subscription-billing-attempt-failure-event |
| subscription_billing_attempt_challenged (1) | env `subscriptionBillingAttempt` (nextActionUrl), `subscriptionContract`; as above | as above | wave5-subscription-billing-attempt-challenged-event |
| subscription_contract_updated (1) | env `subscriptionContract`, `customer` (read through `SubscriptionContract.customer` by id); caused by subscriptionDraftCommit, subscriptionContractActivate, -Pause, -Cancel, fired on their payload's `contract` | [V tasks.json]; payload key [doc]; that these fire it [I] | wave5-subscription-contract-updated-event |

## Probes (a later oracle run on the store)

Needs a subscriptions app on a development store (the scope `write_own_subscription_contracts`). Workflows trigger -> Log
output reading every env key; then sellingPlanGroupUpdate (rename) and sellingPlanGroupDelete; a contract through
subscriptionContractAtomicCreate, then subscriptionContractPause and a draft commit (one run each? does a status
change fire updated as well?); subscriptionBillingAttemptCreate with the test gateway's success, failure
(insufficient funds) and 3-D Secure cards (success, failure, challenged).
