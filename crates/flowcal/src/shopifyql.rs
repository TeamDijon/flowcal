//! ShopifyQL, the subset Flow's Get analytics data needs locally, for the fixture store's `shopifyqlQuery`. lsf runs
//! its own (`--store lsf:<url>`, the sales schema); this evaluator answers the same shape over the fixture store's
//! orders: `{ tableData: { columns: [{ name, dataType, displayName }], rows: [{ <column>: value }] }, parseErrors }`
//! (rows keyed by column name, money as "20.00", counts as numbers: lsf 0.3.0, probed 2026-11-22; Shopify's
//! shopifyqlQuery [doc shopify.dev .../queries/shopifyqlQuery]).
//!
//! `FROM sales SHOW <metrics> [WHERE <dim> <op> <value> [AND|OR ...]] [GROUP BY <dims>] [SINCE <date>] [UNTIL <date>]
//! [ORDER BY <col> [ASC|DESC], ...] [LIMIT n]`. Metrics: gross_sales, discounts, net_sales, taxes, shipping,
//! total_sales, orders, quantity_ordered, average_order_value. Dimensions: product_title, product_type,
//! product_vendor, variant_sku, day, month, year. Dates: `2026-11-01`, `today`, `yesterday`, `-30d` (`d`, `w`, `m`,
//! `y`), by UTC day, on the order's processedAt (else createdAt). Sales are line items: gross = price × quantity;
//! discounts are the lines' discount allocations, negative (Shopify's sales report); net = gross + discounts;
//! taxes the lines' tax lines; shipping the order's shipping lines (only with no product dimension); total =
//! net + taxes + shipping; average_order_value = (gross + discounts) / orders [I: Shopify's report definitions].
//! Anything else (another table, COMPARE TO, TIMESERIES, VISUALIZE, functions): `not covered: ShopifyQL <x>`.

use crate::{not_covered, time, Result};
use serde_json::{json, Map, Value};

const METRICS: &[&str] = &["gross_sales", "discounts", "net_sales", "taxes", "shipping", "total_sales", "orders", "quantity_ordered", "average_order_value"];
const DIMS: &[&str] = &["product_title", "product_type", "product_vendor", "variant_sku", "day", "month", "year"];
const CLAUSES: &[&str] = &["FROM", "SHOW", "WHERE", "GROUP", "SINCE", "UNTIL", "ORDER", "LIMIT", "TIMESERIES", "COMPARE", "VISUALIZE", "DURING", "WITH", "HAVING"];
const DAY: i64 = 86_400_000;

fn words(q: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut quote = false;
    for ch in q.chars() {
        if quote {
            cur.push(ch);
            if ch == '\'' {
                quote = false;
            }
        } else if ch == '\'' {
            quote = true;
            cur.push(ch);
        } else if ch.is_whitespace() || ch == ',' {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_clause(w: &str) -> bool {
    CLAUSES.iter().any(|c| c.eq_ignore_ascii_case(w))
}

fn day_of(s: &str, now: i64) -> Result<i64> {
    let s = s.trim_matches('\'');
    let today = now.div_euclid(DAY);
    match s.to_ascii_lowercase().as_str() {
        "today" => return Ok(today),
        "yesterday" => return Ok(today - 1),
        _ => {}
    }
    if let Some(rest) = s.strip_prefix('-') {
        let (n, unit) = rest.split_at(rest.len().saturating_sub(1));
        if let Ok(n) = n.parse::<i64>() {
            return match unit {
                "d" => Ok(today - n),
                "w" => Ok(today - 7 * n),
                "m" => Ok(time::add_months(now, -n).div_euclid(DAY)),
                "y" => Ok(time::add_months(now, -12 * n).div_euclid(DAY)),
                _ => not_covered(format!("ShopifyQL date {s}")),
            };
        }
    }
    time::parse(s).map(|ms| ms.div_euclid(DAY)).map_or_else(|| not_covered(format!("ShopifyQL date {s}")), Ok)
}

fn num(v: Option<&Value>) -> f64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        Some(Value::String(s)) => s.parse().unwrap_or(0.0),
        Some(Value::Object(o)) => num(o.get("amount").or(o.get("shopMoney"))),
        _ => 0.0,
    }
}

fn money_sum(list: Option<&Value>, path: &str) -> f64 {
    list.and_then(Value::as_array).into_iter().flatten().map(|x| num(x.pointer(path).or(x.get("price")).or(x.get("amount")))).sum()
}

/// One sales line: its order, its dimension values and its metric parts.
struct Line {
    order: String,
    dims: Map<String, Value>,
    gross: f64,
    discounts: f64,
    taxes: f64,
    shipping: f64,
    qty: f64,
}

fn lines(orders: &[Value], product_dim: bool) -> Vec<(i64, Line)> {
    let mut out = vec![];
    for o in orders {
        let Some(at) = ["processedAt", "createdAt"].iter().find_map(|k| o.get(*k).and_then(Value::as_str).and_then(time::parse)) else { continue };
        let id = o.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let (y, m, d, ..) = time::fields(at);
        let items = o.get("lineItems").map(|l| l.get("nodes").unwrap_or(l)).and_then(Value::as_array).cloned().unwrap_or_default();
        let shipping = money_sum(o.get("shippingLines").map(|l| l.get("nodes").unwrap_or(l)), "/priceSet/shopMoney/amount");
        for (n, li) in items.iter().enumerate() {
            let qty = num(li.get("quantity"));
            let price = num(li.pointer("/priceSet/shopMoney/amount").or(li.pointer("/originalUnitPriceSet/shopMoney/amount")).or(li.get("originalUnitPrice")).or(li.get("price")));
            let s = |k: &str| li.get(k).cloned().unwrap_or(Value::Null);
            let mut dims = Map::new();
            dims.insert("product_title".into(), li.pointer("/product/title").cloned().unwrap_or_else(|| s("title")));
            dims.insert("product_type".into(), li.pointer("/product/productType").cloned().unwrap_or(Value::Null));
            dims.insert("product_vendor".into(), li.pointer("/product/vendor").cloned().unwrap_or_else(|| s("vendor")));
            dims.insert("variant_sku".into(), li.pointer("/variant/sku").cloned().unwrap_or_else(|| s("sku")));
            dims.insert("day".into(), json!(format!("{y:04}-{m:02}-{d:02}")));
            dims.insert("month".into(), json!(format!("{y:04}-{m:02}-01")));
            dims.insert("year".into(), json!(format!("{y:04}-01-01")));
            out.push((at.div_euclid(DAY), Line {
                order: id.clone(),
                dims,
                gross: price * qty,
                discounts: -money_sum(li.get("discountAllocations"), "/allocatedAmountSet/shopMoney/amount"),
                taxes: money_sum(li.get("taxLines"), "/priceSet/shopMoney/amount"),
                // The order's shipping, on its first line, when no product dimension splits it.
                shipping: if n == 0 && !product_dim { shipping } else { 0.0 },
                qty,
            }));
        }
    }
    out
}

fn data_type(col: &str) -> &'static str {
    match col {
        "orders" | "quantity_ordered" => "INTEGER",
        "day" => "DAY_TIMESTAMP",
        "month" => "MONTH_TIMESTAMP",
        "year" => "YEAR_TIMESTAMP",
        c if METRICS.contains(&c) => "MONEY",
        _ => "STRING",
    }
}

fn display(col: &str) -> String {
    let s = col.replace('_', " ");
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// A WHERE condition on dimensions: `a = 'x' AND b != 'y' OR ...` (AND binds tighter).
fn where_ok(cond: &[String], dims: &Map<String, Value>) -> Result<bool> {
    if cond.is_empty() {
        return Ok(true);
    }
    let mut any = false;
    for group in cond.split(|w| w.eq_ignore_ascii_case("OR")) {
        let mut all = true;
        for c in group.split(|w| w.eq_ignore_ascii_case("AND")) {
            let [col, op, val] = c else { return not_covered(format!("ShopifyQL WHERE {}", c.join(" "))) };
            if !DIMS.contains(&col.as_str()) {
                return not_covered(format!("ShopifyQL WHERE on {col}"));
            }
            let got = dims.get(col).map(crate::js_string).unwrap_or_default();
            let want = val.trim_matches('\'');
            all &= match op.as_str() {
                "=" => got == want,
                "!=" => got != want,
                o => return not_covered(format!("ShopifyQL WHERE operator {o}")),
            };
        }
        any |= all;
    }
    Ok(any)
}

/// The Admin's shopifyqlQuery answer for `q` over `orders`, with `now` the store's clock (ms).
pub fn run(q: &str, orders: &[Value], now: i64) -> Result<Value> {
    let w = words(q);
    let mut parts: Vec<(String, Vec<String>)> = vec![];
    for x in &w {
        if is_clause(x) {
            parts.push((x.to_ascii_uppercase(), vec![]));
        } else if let Some(p) = parts.last_mut() {
            p.1.push(x.clone());
        } else {
            return Ok(json!({ "tableData": null, "parseErrors": [format!("Syntax Error: unexpected '{x}'")] }));
        }
    }
    let get = |k: &str| parts.iter().find(|(c, _)| c == k).map(|(_, v)| v.clone());
    for (c, _) in &parts {
        if ["TIMESERIES", "COMPARE", "VISUALIZE", "DURING", "WITH", "HAVING"].contains(&c.as_str()) {
            return not_covered(format!("ShopifyQL {c}"));
        }
    }
    let Some(from) = get("FROM") else { return Ok(json!({ "tableData": null, "parseErrors": ["Syntax Error: FROM is required"] })) };
    match from.first().map(|t| t.to_lowercase()) {
        Some(t) if t == "sales" => {}
        Some(t) => return not_covered(format!("ShopifyQL table {t}")),
        None => return Ok(json!({ "tableData": null, "parseErrors": ["Syntax Error: FROM needs a table"] })),
    }
    let Some(show) = get("SHOW").filter(|s| !s.is_empty()) else { return Ok(json!({ "tableData": null, "parseErrors": ["Syntax Error: SHOW is required"] })) };
    for m in &show {
        if !METRICS.contains(&m.as_str()) {
            return not_covered(format!("ShopifyQL metric {m}"));
        }
    }
    let group: Vec<String> = match get("GROUP") {
        Some(g) if g.first().is_some_and(|b| b.eq_ignore_ascii_case("BY")) => g[1..].to_vec(),
        Some(_) => return Ok(json!({ "tableData": null, "parseErrors": ["Syntax Error: GROUP needs BY"] })),
        None => vec![],
    };
    for d in &group {
        if !DIMS.contains(&d.as_str()) {
            return not_covered(format!("ShopifyQL dimension {d}"));
        }
    }
    let one = |k: &str| -> Result<Option<i64>> {
        match get(k) {
            Some(v) if v.len() == 1 => day_of(&v[0], now).map(Some),
            Some(v) => not_covered(format!("ShopifyQL {k} {}", v.join(" "))),
            None => Ok(None),
        }
    };
    let (since, until) = (one("SINCE")?, one("UNTIL")?.unwrap_or(now.div_euclid(DAY)));
    let cond = get("WHERE").unwrap_or_default();
    let product_dim = group.iter().any(|d| d.starts_with("product_") || d == "variant_sku") || !cond.is_empty();

    // Group the lines in the range.
    let mut groups: Vec<(Vec<Value>, Vec<Line>)> = vec![];
    for (day, l) in lines(orders, product_dim) {
        if since.is_some_and(|s| day < s) || day > until || !where_ok(&cond, &l.dims)? {
            continue;
        }
        let key: Vec<Value> = group.iter().map(|d| l.dims.get(d).cloned().unwrap_or(Value::Null)).collect();
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(l),
            None => groups.push((key, vec![l])),
        }
    }
    if groups.is_empty() && group.is_empty() {
        groups.push((vec![], vec![]));
    }
    let money = |x: f64| json!(format!("{:.2}", (x * 100.0).round() / 100.0 + 0.0));
    let mut rows: Vec<Map<String, Value>> = groups
        .iter()
        .map(|(key, ls)| {
            let sum = |f: fn(&Line) -> f64| ls.iter().map(f).sum::<f64>();
            let mut orders: Vec<&str> = ls.iter().map(|l| l.order.as_str()).collect();
            orders.sort();
            orders.dedup();
            let n = orders.len() as f64;
            let (gross, disc, tax, ship) = (sum(|l| l.gross), sum(|l| l.discounts), sum(|l| l.taxes), sum(|l| l.shipping));
            let mut r = Map::new();
            for (d, v) in group.iter().zip(key) {
                r.insert(d.clone(), v.clone());
            }
            for m in &show {
                let v = match m.as_str() {
                    "gross_sales" => money(gross),
                    "discounts" => money(disc),
                    "net_sales" => money(gross + disc),
                    "taxes" => money(tax),
                    "shipping" => money(ship),
                    "total_sales" => money(gross + disc + tax + ship),
                    "orders" => json!(orders.len()),
                    "quantity_ordered" => json!(sum(|l| l.qty) as i64),
                    _ => money(if n > 0.0 { (gross + disc) / n } else { 0.0 }),
                };
                r.insert(m.clone(), v);
            }
            r
        })
        .collect();

    // ORDER BY (default: the dimensions, ascending), then LIMIT (default 1000 [doc]).
    let order: Vec<(String, bool)> = match get("ORDER") {
        Some(o) if o.first().is_some_and(|b| b.eq_ignore_ascii_case("BY")) => {
            let mut out: Vec<(String, bool)> = vec![];
            for t in &o[1..] {
                match t.to_ascii_uppercase().as_str() {
                    "ASC" => {}
                    "DESC" => {
                        if let Some(last) = out.last_mut() {
                            last.1 = true;
                        }
                    }
                    _ => out.push((t.clone(), false)),
                }
            }
            out
        }
        Some(_) => return Ok(json!({ "tableData": null, "parseErrors": ["Syntax Error: ORDER needs BY"] })),
        None => group.iter().map(|d| (d.clone(), false)).collect(),
    };
    for (c, _) in &order {
        if !group.contains(c) && !show.contains(c) {
            return Ok(json!({ "tableData": null, "parseErrors": [format!("Semantic Error: ORDER BY {c} is not a column of the query")] }));
        }
    }
    rows.sort_by(|a, b| {
        for (c, desc) in &order {
            let (x, y) = (a.get(c).unwrap_or(&Value::Null), b.get(c).unwrap_or(&Value::Null));
            let o = match (x.as_f64().or_else(|| METRICS.contains(&c.as_str()).then(|| num(Some(x)))), y.as_f64().or_else(|| METRICS.contains(&c.as_str()).then(|| num(Some(y))))) {
                (Some(p), Some(q)) => p.partial_cmp(&q).unwrap_or(std::cmp::Ordering::Equal),
                _ => crate::js_string(x).cmp(&crate::js_string(y)),
            };
            let o = if *desc { o.reverse() } else { o };
            if o != std::cmp::Ordering::Equal {
                return o;
            }
        }
        std::cmp::Ordering::Equal
    });
    let limit = match get("LIMIT") {
        Some(v) if v.len() == 1 => match v[0].parse::<usize>() {
            Ok(n) => n,
            Err(_) => return Ok(json!({ "tableData": null, "parseErrors": [format!("Syntax Error: LIMIT {}", v[0])] })),
        },
        Some(v) => return not_covered(format!("ShopifyQL LIMIT {}", v.join(" "))),
        None => 1000,
    };
    rows.truncate(limit);
    let columns: Vec<Value> = group.iter().chain(show.iter()).map(|c| json!({ "name": c, "dataType": data_type(c), "displayName": display(c) })).collect();
    Ok(json!({ "tableData": { "columns": columns, "rows": rows }, "parseErrors": [] }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orders() -> Vec<Value> {
        vec![
            json!({ "id": "gid://shopify/Order/1", "processedAt": "2026-11-10T10:00:00Z", "lineItems": [
                { "title": "Mug", "quantity": 2, "priceSet": { "shopMoney": { "amount": "10.00" } } },
                { "title": "Tee", "quantity": 1, "priceSet": { "shopMoney": { "amount": "25.00" } } }] }),
            json!({ "id": "gid://shopify/Order/2", "processedAt": "2026-10-01T10:00:00Z", "lineItems": [
                { "title": "Mug", "quantity": 1, "priceSet": { "shopMoney": { "amount": "10.00" } } }] }),
        ]
    }

    fn now() -> i64 {
        time::parse("2026-11-22T12:00:00Z").unwrap()
    }

    #[test]
    fn as_lsf_answers() {
        // The four queries probed on lsf 0.3.0 (2026-11-22) over the same two orders.
        let r = run("FROM sales SHOW gross_sales, net_sales, total_sales, orders GROUP BY product_title SINCE 2026-11-01 UNTIL 2026-11-30", &orders(), now()).unwrap();
        assert_eq!(r["tableData"]["rows"], json!([{ "product_title": "Mug", "gross_sales": "20.00", "net_sales": "20.00", "total_sales": "20.00", "orders": 1 }, { "product_title": "Tee", "gross_sales": "25.00", "net_sales": "25.00", "total_sales": "25.00", "orders": 1 }]));
        assert_eq!(r["tableData"]["columns"][0], json!({ "name": "product_title", "dataType": "STRING", "displayName": "Product title" }));
        let r = run("FROM sales SHOW total_sales, orders SINCE -30d", &orders(), now()).unwrap();
        assert_eq!(r["tableData"]["rows"], json!([{ "total_sales": "45.00", "orders": 1 }]));
        let r = run("FROM sales SHOW total_sales GROUP BY month SINCE 2026-09-01 UNTIL 2026-11-30 ORDER BY month", &orders(), now()).unwrap();
        assert_eq!(r["tableData"]["rows"], json!([{ "month": "2026-10-01", "total_sales": "10.00" }, { "month": "2026-11-01", "total_sales": "45.00" }]));
        let r = run("FROM sales SHOW quantity_ordered WHERE product_title = 'Mug' SINCE -90d", &orders(), now()).unwrap();
        assert_eq!(r["tableData"]["rows"], json!([{ "quantity_ordered": 3 }]));
    }

    #[test]
    fn limits_and_errors() {
        let r = run("FROM sales SHOW gross_sales GROUP BY product_title ORDER BY gross_sales DESC LIMIT 1", &orders(), now()).unwrap();
        assert_eq!(r["tableData"]["rows"], json!([{ "product_title": "Mug", "gross_sales": "30.00" }]));
        assert!(run("FROM sessions SHOW sessions", &orders(), now()).unwrap_err().is_not_covered());
        assert!(run("FROM sales SHOW total_sales TIMESERIES day", &orders(), now()).unwrap_err().is_not_covered());
        assert_eq!(run("SHOW total_sales", &orders(), now()).unwrap()["parseErrors"][0], "Syntax Error: FROM is required");
    }
}
