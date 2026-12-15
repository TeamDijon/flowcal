# Fidelity: catalog, inventory and B2B triggers (wave 5)

`crates/flowcal/src/tasks/triggers/catalog.rs`; company_contact_permission_assigned in `triggers/resources.rs`. Kit:
`fixtures/conformance/wave5-catalog.json` (`--only wave5-catalog`, both stores). Sources: [V] seen on the store,
[doc] Shopify's documentation, [I] inferred. Env keys and types: the catalogue's return fields in lower camel [V
tasks.json 2026-11-22]; step input: the params, a resource as `<snake>_id`, a scalar under its snake name [V wave 2
rule]. A deletion's env: the id and the legacy id (UnsignedInt64, a string in the Admin API [doc]), as
draft_order_deleted's. Flow's pages: help.shopify.com/en/manual/shopify-flow/reference/triggers/<name> [doc].

| Task | Row | Source | Kit |
|---|---|---|---|
| product_deleted (0.1) | env `productId`, `productLegacyResourceId`, `title` (the event's; fired by id while the store holds the product, its title; null otherwise); fired directly (productDelete answers `deletedProductId`) | names [V tasks.json]; title by id [I] | wave5-product-deleted-event, -direct-title (both) |
| product_variant_added (0.1) | env `product`, `productVariant`; by id the variant is the root, its product read in the same query (a `Rel`); fired directly (productVariantsBulkCreate answers a list) | [V tasks.json]; cause [I] | wave5-product-variant-added-event |
| product_variant_deleted (0.1) | env `product`, `productVariantId`, `productVariantLegacyResourceId`, `inventoryQuantityPrior` (event; null by id); by id the product through `productVariant.product` while the store holds it, or the event's `productId` | [V tasks.json]; by id [I] | wave5-product-variant-deleted-event |
| variant_in_stock_updated (0.1) | env `productVariant`; fired directly or on an event (quantity from 0 or less to above 0 [doc]; inventory mutations answer an inventoryAdjustmentGroup) | [V tasks.json]; [doc] | wave5-variant-in-stock-updated-event |
| variant_out_of_stock_updated (0.1) | env `productVariant`; as above (quantity reaches 0 [doc]) | [V tasks.json]; [doc] | wave5-variant-out-of-stock-updated-event |
| collection_deleted (0.1) | env `collectionId`, `collectionLegacyResourceId`; no store read; fired directly (collectionDelete answers `deletedCollectionId`) | [V tasks.json]; [doc] | wave5-collection-deleted-direct (both) |
| inventory_item_deleted (0.1) | env `inventoryItemId`, `inventoryItemLegacyResourceId`; no store read; fired directly | [V tasks.json]; cause [I] | wave5-inventory-item-deleted-direct (both) |
| inventory_transfer_complete (1.0) | env `inventoryTransfer` (TRANSFERRED); a transfer the store lacks fails step 1 "Missing resource for inventoryTransfer" [V wave 6 runs/trig-inventory_transfer_complete, _ready_to_ship] (control.md); fired directly or on an event (completion follows the shipments' receipt) | [V tasks.json]; [doc: InventoryTransferStatus]; cause [I] | wave5-inventory-transfer-complete-event |
| inventory_transfer_ready_to_ship (1.0) | env `inventoryTransfer` (READY_TO_SHIP); caused by inventoryTransferMarkAsReadyToShip (payload `inventoryTransfer`) | [V tasks.json]; [doc] | wave5-inventory-transfer-ready-to-ship-event |
| company_contact_permission_assigned (0.1) | env `companyContact` (loaded by id), `companyLocation`, `permissionName` (from the event; null by id); fired directly (companyContactAssignRole answers a role assignment) | [V tasks.json]; by id [I] | wave5-company-contact-permission-assigned-event |

## Probes (a later oracle run on the store)

Workflows trigger -> Log output reading every env key, then: productDelete on a test product (is `title` the
deleted product's?); productVariantsBulkCreate / productVariantsBulkDelete (one run per variant? the prior quantity);
inventoryAdjustQuantities to 0 and back to 5 on a tracked variant (out of stock, back in stock); collectionDelete;
an inventory item deleted with its variant (does inventory_item_deleted fire?); an inventory transfer marked ready
to ship, then received (complete); companyContactAssignRole with "Location admin" (the `permissionName` text).
