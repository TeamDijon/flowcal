//! Selling plan and subscription triggers (wave 5). Env keys: the catalogue's return fields in lower camel [V
//! tasks.json 2026-11-22]. A billing attempt is the root, its order and contract reached from it in one query
//! (`SubscriptionBillingAttempt.order`, `.subscriptionContract` [doc]); a contract's customer through
//! `SubscriptionContract.customer` [doc]. `caused_by` [doc: Admin 2026-10 payloads]: sellingPlanGroupUpdate answers
//! `sellingPlanGroup`; subscriptionDraftCommit and the contract status mutations (Activate, Pause, Cancel) answer
//! `contract` (that they fire Flow's contract updated trigger: [I]). Billing attempt outcomes are asynchronous
//! (subscriptionBillingAttemptCreate answers the attempt before its outcome): fired directly or on an event.
//! selling_plan_group_deleted: sellingPlanGroupDelete answers `deletedSellingPlanGroupId`: fired directly, env the id.
//! Rows: notes/fidelity/wave5-subscriptions.md.

use crate::tasks::triggers_catalog::Gone;
use crate::tasks::triggers_orders::{How, Rel};
use crate::tasks::{Registry, Trigger};

const ATTEMPT: &str = "subscriptionBillingAttempt";
const ATTEMPT_TYPE: &str = "SubscriptionBillingAttempt";
const CONTRACT: (&str, &str, How) = ("subscriptionContract", "subscriptionContract", How::Obj);

pub fn register(r: &mut Registry) {
    r.add("shopify::admin::selling_plan_group_updated", Trigger { env_key: "sellingPlanGroup", gql_type: "SellingPlanGroup", caused_by: &["sellingPlanGroupUpdate"], extra: &["shop"] });
    r.add("shopify::admin::selling_plan_group_deleted", Gone { id_key: "sellingPlanGroupId", legacy_key: None, title: false });
    r.add(
        "shopify::admin::subscription_billing_attempt_success",
        Rel { root: ATTEMPT, gql_type: ATTEMPT_TYPE, fire: ATTEMPT, caused_by: &[], related: &[("order", "order", How::Obj), CONTRACT] },
    );
    r.add("shopify::admin::subscription_billing_attempt_failure", Rel { root: ATTEMPT, gql_type: ATTEMPT_TYPE, fire: ATTEMPT, caused_by: &[], related: &[CONTRACT] });
    r.add("shopify::admin::subscription_billing_attempt_challenged", Rel { root: ATTEMPT, gql_type: ATTEMPT_TYPE, fire: ATTEMPT, caused_by: &[], related: &[CONTRACT] });
    r.add(
        "shopify::admin::subscription_contract_updated",
        Rel {
            root: "subscriptionContract",
            gql_type: "SubscriptionContract",
            fire: "contract",
            caused_by: &["subscriptionDraftCommit", "subscriptionContractActivate", "subscriptionContractPause", "subscriptionContractCancel"],
            related: &[("customer", "customer", How::Obj)],
        },
    );
}
