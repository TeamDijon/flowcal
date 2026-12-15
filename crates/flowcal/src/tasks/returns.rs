//! The returns actions (wave 5): close, reopen, cancel a return, each one generic mutation on the return's id
//! (`returnClose(id)`, `returnReopen(id)`, `returnCancel(id)`, Admin API 2026-10 [doc; lsf's schema]). The step input
//! is assumed the generic envelope [I: not read on the store]. Config field ids are the catalogue's [V tasks.json
//! 2026-11-22]. Rows in notes/fidelity/wave5-returns-actions.md. The return triggers: triggers/returns.rs.

use super::core::{m, Mutation};
use super::{Registry, F};

pub fn register(r: &mut Registry) {
    super::core::add_generic(r, TABLE);
}

const TABLE: &[(&str, Mutation)] = &[
    ("shopify::admin::close_return", m("returnClose", &[(F::Text("return_id"), "id")], &["return_id"])),
    ("shopify::admin::reopen_return", m("returnReopen", &[(F::Text("return_id"), "id")], &["return_id"])),
    ("shopify::admin::cancel_return", m("returnCancel", &[(F::Text("return_id"), "id")], &["return_id"])),
];
