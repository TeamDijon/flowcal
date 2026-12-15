# Fidelity: the B2B family (wave 5)

File: `crates/flowcal/src/tasks/b2b.rs` (generic mutations, core.rs's `Mutation`). Kit:
`fixtures/conformance/wave5-b2b.json` (tag `b2b`; `lsf-only` where the fixture store does not model the mutation).
Ids and config field ids are the store's catalogue [V tasks.json 2026-11-22]. [doc] pages as in wave5-payments.md
(read 2026-11-22); arguments checked against lsf 0.3.0's 2026-10 schema. Step inputs: the generic envelope
`{ mutation_name, argument_paths_by_id, api_version, error_on_empty_args, gid_properties, ...fields }`, the store's
shape for its generic actions [V wave 2], assumed for these [I].

| Task | Row | Source | Kit |
|---|---|---|---|
| delete_company (0.1) | generic `companyDelete(id)` | [doc: mutations/companyDelete, answers deletedCompanyId; lsf schema]; generic [I] | b2b-delete-company-test-run (both), b2b-delete-company-created (lsf: company_created -> deleted) |
| remove_catalog_from_company_location (0.1) | generic `catalogContextUpdate(catalogId, contextsToRemove: { companyLocationIds: [company_location_id] })` (the id kept as rendered in the step input, a list of one in the call); error_on_empty_args and gid_properties only `company_location_id` | [doc: mutations/catalogContextUpdate, CatalogContextInput; lsf schema]; the envelope [V wave 6 runs/wave5-company-location-created-remove-catalog step 2]; the sibling of add_catalog_to_company_location (companies.rs, a plain write) [I] | b2b-remove-catalog-test-run (both); production not in the kit: lsf seeds no catalog |
| send_b2b_access_email (0.1) | generic, **recorded**: the run's outbox `{ kind: b2b_access_email, companyContactId }`, trace mutation `outbox`, no call; mutation_name `companyContactSendWelcomeEmail` (argument companyContactId), api_version `unstable` | the envelope [V wave 6 runs/wave5-company-contact-created-b2b-access step 2]; the action "sends an access email to a company contact", used after Company contact created / assigned permission [doc: actions/send-b2b-access-email]; the mutation Flow runs is not public: companyContactSendWelcomeEmail is gone from 2026-10 (its page 404s, lsf's schema lacks it), customerSendAccountInviteEmail is the legacy customer-account invite, not B2B [doc] [I]; the recipient (the contact's customer's email) not looked up [I] | b2b-access-email-test-run, b2b-access-email-recorded (both) |

Probes for a later oracle run (a development store, B2B plan needed for the company tasks):
- delete_company: Company created -> Delete company; the step input (generic envelope? mutation_name companyDelete?).
- remove_catalog_from_company_location: the step input; whether the location id goes as a list in argument_paths_by_id.
- send_b2b_access_email: Company contact created -> Send B2B access email; the step input's mutation_name (the internal mutation), whether a test run stubs it or halts.
