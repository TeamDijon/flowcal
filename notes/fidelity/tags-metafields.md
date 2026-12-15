# Fidelity: tags, metafields, notes (wave 1a)

Families `crates/flowcal/src/tasks/tags.rs`, `metafields.rs`, `notes.rs`; kit `fixtures/conformance/tags-metafields.json`
(25 cases, each passing on the fixture store and on lsf 0.3.0, 2026-11-22). Every tag, metafield and note task of the
catalogue (`catalog/tasks.json`, the store's automationTasks) is covered: 8 tag tasks, 18 metafield tasks, the
definition task, 3 note tasks. The catalogue has no other task of these families.

Sources: [V] seen on the store; [V lsf] seen on lsf 0.3.0 (its Admin, which follows Shopify's); [doc] Shopify's Admin
reference / Flow's docs; [I] inferred. Rows marked [doc] for the step input go to wave 2 (the store's sign-in is live)
to be read on a run.

## Tags

All: step input `{ <owner>_id, tags }` (the id a Liquid text, tags a list of Liquid texts), output null; one call;
a userError fails the step `<mutation>: <messages>`; stubbed in a test run.

| Task | Row | Source | Kit |
|---|---|---|---|
| add_order_tags (0.1) | `tagsAdd(id, tags)` | input [V oracle day 2026-11-22]; [V wave 2 tm-order.stepruns.json, run WyJURVNUIiwi] | tags-order-add-remove, tags-test-run-stubbed, wave2-tm-order |
| remove_order_tags (0.1) | `tagsRemove(id, tags)`; a tag the order lacks is no error | input [V wave 2 tm-order.stepruns.json, run WyJURVNUIiwi]; missing tag [doc], [V lsf] | tags-order-add-remove, tags-test-run-stubbed, wave2-tm-order |
| add_customer_tags (0.1) | `tagsAdd` | input [V oracle day]; [V wave 2 tm-customer.stepruns.json, run WyJURVNUIiwi]; production wrote the tag [V wave 2 prod-customer-created.0.stepruns.json, run WyJQUk9EVUNU; prod/end-state.json] | tags-customer-add-remove, wave2-tm-customer, wave2-prod-customer-created |
| remove_customer_tags (0.1) | `tagsRemove` | input [V wave 2 tm-customer.stepruns.json, run WyJURVNUIiwi]; [V lsf] | tags-customer-add-remove, wave2-tm-customer |
| add_product_tags (0.1) | `tagsAdd` | input [V wave 2 res-product.stepruns.json, run WyJURVNUIiwi]; production [V wave 2 prod-product.1.stepruns.json, run WyJQUk9EVUNU] | tags-product-add-remove, wave2-res-product, wave2-prod-product-status |
| remove_product_tags (0.1) | `tagsRemove` | input [V wave 2 res-product.stepruns.json, run WyJURVNUIiwi]; [V lsf] | tags-product-add-remove, wave2-res-product |
| add_draft_order_tags (0.1) | `tagsAdd` | input [V wave 2 tm-company-location.stepruns.json, run WyJURVNUIiwi] | tags-draft-order-add-remove, wave2-tm-company-location |
| remove_draft_order_tags (0.1) | `tagsRemove` | input [V wave 2 tm-company-location.stepruns.json, run WyJURVNUIiwi]; [V lsf] | tags-draft-order-add-remove, wave2-tm-company-location |

Not modelled: an empty tag list (the Admin answers "Tags can't be blank" as a userError [V lsf], so the step would
fail; Flow's save may refuse it first, unread).

## Metafields

Update (`add_<owner>_metafield` 1.0): step input `{ <owner>_id, metafield, value }`, `metafield` the field's JSON parsed
as is (`{ namespace, key, type }`, the catalogue's default `{"namespace": "", "key":"", "type":""}`); one
`metafieldsSet(metafields: [{ ownerId, namespace, key, type, value }])`. Remove (`remove_<owner>_metafield` 1.0): step
input `{ <owner>_id, metafield }`; one `metafieldsDelete(metafields: [{ ownerId, namespace, key }])`; a metafield the
owner lacks answers `deletedMetafields: [null]`, no error [doc], [V lsf] (metafield-remove-absent).

| Task | Row | Source | Kit |
|---|---|---|---|
| add_customer_metafield | metafieldsSet | input [V oracle day 2026-11-22]; [V wave 2 tm-customer.stepruns.json, run WyJURVNUIiwi]; production [V wave 2 prod-customer-tags-added.0.stepruns.json, run WyJQUk9EVUNU] | metafield-customer-set-remove, metafield-wrong-type, metafield-wrong-value |
| remove_customer_metafield | metafieldsDelete | input [V wave 2 tm-customer.stepruns.json, run WyJURVNUIiwi] | metafield-customer-set-remove, metafield-remove-absent |
| add_order_metafield / remove_order_metafield | the same, owner the order | input [V wave 2 tm-order.stepruns.json, run WyJURVNUIiwi]; call [doc] | metafield-order-set-remove, metafield-order-store-readback (lsf's end state lists no order metafields) |
| add_product_metafield / remove_product_metafield | owner the product | input [V wave 2 res-product.stepruns.json, run WyJURVNUIiwi]; call [doc] | metafield-product-set-remove |
| add_product_variant_metafield / remove_product_variant_metafield | id field `variant_id` (preorder variants) | [doc] | metafield-product-variant-set-remove |
| add_draft_order_metafield / remove_draft_order_metafield | owner the draft order | input [V wave 2 tm-company-location.stepruns.json, run WyJURVNUIiwi]; call [doc] | metafield-draft-order-set-remove |
| add_collection_metafield / remove_collection_metafield | owner the collection | input [V wave 2 tm-company-location.stepruns.json, run WyJURVNUIiwi]; call [doc] | metafield-collection-set-remove |
| add_company_metafield / remove_company_metafield | owner the company | input [V wave 2 tm-company-location.stepruns.json, run WyJURVNUIiwi]; call [doc] | metafield-company-set-remove |
| add_company_location_metafield / remove_company_location_metafield | owner the company location | input [V wave 2 tm-company-location.stepruns.json, run WyJURVNUIiwi]; call [doc] | metafield-company-location-set-remove |
| add_shop_metafield / remove_shop_metafield | no id field: the shop's id read first (`{ shop { id } }`), then the same call | fields [V catalogue]; input (no id) [V wave 2 tm-customer.stepruns.json, run WyJURVNUIiwi]; the read [I] | metafield-shop-set-remove, wave2-tm-customer |
| create_metafield_definition (0.1) | generic metafieldDefinitionCreate {name: definition.name, description: definition.description, namespace: definition.namespace, key: definition.key, owner_type: definition.ownerType, type: definition.type}, error_on_empty_args and gid_properties `[]` (no id field); the call `metafieldDefinitionCreate(definition: {...})` follows the paths, a blank description sent as "" (wave 1 left it out [I]: updated); a key in use for that owner type: TAKEN "Key is in use for Product metafields on the 'custom' namespace." | input [V wave 2 tm-customer.stepruns.json, run WyJURVNUIiwi]; TAKEN text [V lsf] | wave2-tm-customer, metafield-definition-create (updated: generic input), metafield-definition-then-wrong-type |

Refusals (each a userError, which fails the step with it):
- a type not the definition's: INVALID_TYPE "Type 'single_line_text_field' must be consistent with the definition's
  type: 'number_integer'." [V lsf 2026-11-22] (metafield-wrong-type; also after create_metafield_definition);
- a number_integer value that is not an integer: INVALID_VALUE "Value must be an integer." [V lsf] (metafield-wrong-value);
- on the fixture store too since stress 11-23 (l4-customers H6; before, any other type was accepted): a boolean not
  true/false "Value must be true or false.", a date not YYYY-MM-DD "Value must be in YYYY-MM-DD format.", a json or
  list.* value that does not parse "Value is invalid JSON: unexpected token at '<value>'" (lsf adds its parser's detail
  in brackets, not reproduced) [I: lsf 0.3.0's texts, c04 on lsf; the store's not read]; an empty number_decimal is
  accepted, as lsf does (stress-store.json `metafield-typed-values-refused`, both);
- a value the definition's regex refuses: INVALID_VALUE (store.json, the 19/11 probe [V]).
- Not modelled on the fixture store: the other types' value checks (decimal, boolean, dates, references, JSON, lists)
  and an unknown type (lsf: INCLUSION "Type isn't included in the list" on a definition). lsf runs them; the fixture
  store accepts the value.

## Notes

| Task | Row | Source | Kit |
|---|---|---|---|
| update_order_note (0.1) | generic orderUpdate {order_id: input.id, note: input.note} (orders.md says the generic shape); the call `orderUpdate(input: { id, note })` | input [V wave 2 tm-order.stepruns.json, run WyJURVNUIiwi] | wave2-tm-order, note-order (updated: generic input), note-order-readback |
| update_customer_note (0.1) | **plain** `{ customer_id, note }` (not generic); `customerUpdate(input: { id, note })` | input [V wave 2 tm-customer.stepruns.json, run WyJURVNUIiwi]; production wrote the note [V wave 2 prod-customer-created.0.stepruns.json, run WyJQUk9EVUNU; prod/end-state.json]; call [doc] | wave2-tm-customer, wave2-prod-customer-created, note-customer, note-customer-readback |
| update_company_note (0.1) | generic companyUpdate {company_id: companyId, note: input.note}; the call `companyUpdate(companyId, input: { note })` | input [V wave 2 tm-company-location.stepruns.json, run WyJURVNUIiwi]; arguments [V lsf schema] | wave2-tm-company-location, note-company (updated: generic input) |
| update_company_location_note (0.1) | generic companyLocationUpdate: row in resources.md | [V wave 2] | wave2-tm-company-location |

`note` is not required in the catalogue: a blank note is written as "" [V wave 2 tm-customer: the step input `note: ""`] (clears it [I]).

## Stores

- Fixture store (store.rs): `metafieldDefinitionCreate` (TAKEN per owner type), the definition's type and
  number_integer checks in `metafieldsSet`, a definition's `ownerType` honoured, `companyUpdate(companyId, input)`.
- LsfStore (lsf.rs): reads ProductVariant, CompanyLocation and Shop (FRAGMENTS); seeds `productVariants` (`{ id,
  productId }`: the product's default variant), `companyLocations` (`{ id, companyId }`: the company's default
  location) and `shop` (lsf's shop) by mapping the fixture's ids, their metafields through metafieldsSet;
  `collectionCreate` takes `collection` in lsf's 2026-10 schema (SEEDS said `input`: no collection could be seeded).
- No difference between the fixture store and lsf in this family. The whole kit on lsf: the lsf-differs cases fail
  as before, and `run/oracle5-four-production-run` fails on main as well (a metafield write leaves the customer's
  updatedAt on lsf: row A9's behaviour, the case not tagged lsf-differs).
