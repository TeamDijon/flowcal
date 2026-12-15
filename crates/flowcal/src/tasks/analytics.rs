//! Get analytics data (`shopify::flow::execute_shopifyql`, 0.1): the step's ShopifyQL query (Liquid) through Admin
//! `shopifyqlQuery(query)` (`Store::query`: lsf runs it; the fixture store evaluates the subset in shopifyql.rs).
//! The result goes to the environment as `getAnalyticsData`, `{ rows }`, each row an object keyed by the query's
//! column names [doc help.shopify.com .../actions/get-analytics-data: `{% for row in getAnalyticsData.rows %}`].
//! A query with parse errors fails the step with them (Flow refuses to activate such a workflow [doc]; a run that
//! meets one at run time fails [I]). The page says the action follows Scheduled time only; Flowcal does not refuse
//! it under another trigger [I: the save check is the store's, not read].

use super::{render_fields, Handler, Kind, Out, Registry, F};
use crate::parse::{Step, Workflow};
use crate::store::Store;
use crate::{error, Result};
use serde_json::{json, Value};

pub fn register(r: &mut Registry) {
    r.add("shopify::flow::execute_shopifyql", Analytics);
}

struct Analytics;

impl Handler for Analytics {
    fn kind(&self) -> Kind {
        Kind::GetData
    }
    fn output_key(&self) -> Option<&'static str> {
        Some("getAnalyticsData")
    }
    fn run(&self, step: &Step, env: &Value, store: &mut dyn Store, _wf: &Workflow) -> Result<Out> {
        let input = render_fields(step, env, &[F::Text("query")])?;
        let q = "query($q: String!) { shopifyqlQuery(query: $q) { tableData { columns { name dataType displayName } rows } parseErrors } }";
        let d = store.query(q, &json!({ "q": crate::js_string(&input["query"]) }))?;
        let a = &d["shopifyqlQuery"];
        if let Some(errs) = a["parseErrors"].as_array().filter(|e| !e.is_empty()) {
            return error(format!("Get analytics data: {}", errs.iter().map(crate::js_string).collect::<Vec<_>>().join("; ")));
        }
        let rows = a.pointer("/tableData/rows").cloned().unwrap_or_else(|| json!([]));
        Ok(Out { input, output: json!({ "rows": rows }), ..Out::default() })
    }
}
