//! Return triggers (wave 5). Env `return` (the catalogue's return field `Return!`) [V tasks.json 2026-11-22];
//! `caused_by`: the Admin mutation (2026-10) whose payload answers the return under `return` [doc:
//! shopify.dev/docs/api/admin-graphql/2026-10/mutations/<name>]: returnRequest, returnApproveRequest,
//! returnDeclineRequest, returnCancel, returnClose, returnProcess, returnReopen. The fixture store holds no returns:
//! a run on it carries the return in its event; on lsf a return is loaded by id. Rows: notes/fidelity/wave5-returns.md.

use crate::tasks::{Registry, Trigger};

pub fn register(r: &mut Registry) {
    let t = |caused_by| Trigger { env_key: "return", gql_type: "Return", caused_by, extra: &["shop"] };
    r.add("shopify::admin::return_requested", t(&["returnRequest"]));
    r.add("shopify::admin::return_approved", t(&["returnApproveRequest"]));
    r.add("shopify::admin::return_declined", t(&["returnDeclineRequest"]));
    r.add("shopify::admin::return_cancelled", t(&["returnCancel"]));
    r.add("shopify::admin::return_closed", t(&["returnClose"]));
    r.add("shopify::admin::return_processed", t(&["returnProcess"]));
    r.add("shopify::admin::return_reopened", t(&["returnReopen"]));
}
