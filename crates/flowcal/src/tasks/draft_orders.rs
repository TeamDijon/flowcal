//! The draft orders family (wave 5): update the note, send the invoice. Both are generic mutations (core.rs's
//! `Mutation`), shaped as their order twins update_order_note and send_order_invoice [V wave 2 for those]; the draft
//! order's step input is assumed the same [I]. Config field ids are the catalogue's [V tasks.json 2026-11-22]; the
//! mutations, Flow's action reference against the Admin API 2026-10 [doc: draftOrderUpdate(id, input),
//! draftOrderInvoiceSend(id, email)]. Rows in notes/fidelity/wave5-draft-orders.md.

use super::core::{m, Mutation};
use super::{Registry, F};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    super::core::add_generic(r, TABLE);
}

const TABLE: &[(&str, Mutation)] = &[
    ("shopify::admin::update_draft_order_note", m("draftOrderUpdate", &[(F::Text("draft_order_id"), "id"), (F::Text("note"), "input.note")], &["draft_order_id"])),
    (
        "shopify::admin::send_draft_order_invoice",
        Mutation {
            name: "draftOrderInvoiceSend",
            args: &[
                (F::Text("draft_order_id"), "id"),
                (F::Text("to"), "email.to"),
                (F::Text("from"), "email.from"),
                (F::Text("subject"), "email.subject"),
                (F::Text("custom_message"), "email.customMessage"),
            ],
            ids: &["draft_order_id"],
            input_as: None,
            record: Some(invoice),
        },
    ),
];

/// Send draft order invoice: recorded, not sent, as send_order_invoice (tasks/orders.rs): the trace entry's
/// `mutation` is `outbox`, its `result.outbox` the rendered message (the run's outbox collects it). No Admin call.
fn invoice(i: &Value) -> Value {
    let entry = json!({ "kind": "draft_order_invoice", "draftOrderId": i["draft_order_id"], "to": i["to"], "from": i["from"], "subject": i["subject"], "customMessage": i["custom_message"] });
    json!({ "outbox": [entry] })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_draft_invoice_is_recorded_not_sent() {
        let r = invoice(&json!({ "draft_order_id": "gid://shopify/DraftOrder/1", "to": "a@b.c", "from": "s@b.c", "subject": "Hi", "custom_message": "" }));
        assert_eq!(r["outbox"][0]["kind"], "draft_order_invoice");
        assert_eq!(r["outbox"][0]["draftOrderId"], "gid://shopify/DraftOrder/1");
    }

    #[test]
    fn the_note_goes_beside_the_id() {
        let g = &TABLE[0].1;
        assert_eq!(g.variables(&json!({ "draft_order_id": "gid://shopify/DraftOrder/1", "note": "n" })), json!({ "id": "gid://shopify/DraftOrder/1", "input": { "note": "n" } }));
    }
}
