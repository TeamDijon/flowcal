//! The products family, and the other resource actions of wave 1c: update product status, add product to collections,
//! remove product from collections, delete customer. Flow runs all four as generic mutations (`productUpdate` with
//! `input.status`, `input.collectionsToJoin`, `input.collectionsToLeave`; `customerDelete`) [V wave 2 2026-11-22:
//! runs/res-product, runs/tm-customer, prod/prod-product.1]: they are rows of core.rs's table ([`super::core::GENERIC`]),
//! registered there. Rows: notes/fidelity/resources.md.

use super::Registry;

pub fn register(_r: &mut Registry) {}
