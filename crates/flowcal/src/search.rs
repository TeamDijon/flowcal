//! The fixture store's search: Shopify's search syntax as Get data sends it (`<root>(query:, sortKey:, reverse:)`),
//! on one list of records. [doc shopify.dev/docs/api/usage/search-syntax] for the grammar; the fields per root from
//! the Admin GraphQL query pages (shopify.dev/docs/api/admin-graphql/latest/queries/products, .../productVariants,
//! .../orders, .../customers, .../draftOrders); what Flow did with each, [V stress 11-23,
//! fixtures/stress/l5-inventory/runs/p02..p11].
//!
//! - Grammar: terms joined by AND (or by a space), OR, `NOT term`, `-term`, parentheses. **OR binds tighter than AND**
//!   ([doc] "OR has a higher operator precedence than AND"; [V p11 P4]: `tag:Premium OR tag:sample AND status:active`
//!   is `(A OR B) AND C`). An unbalanced `(` is closed at the end and a stray `)` dropped [V p07, p08].
//! - A term: `field:value`, `field:>v` (`<`, `>=`, `<=`), quoted values, a `*` suffix for a prefix match, free text.
//! - A field the root knows and Flowcal models filters (the tables below). A field the root knows and Flowcal does not
//!   model fails the step `not covered: search field <f> on <root>`. A field the root does not know: Flow ignores the
//!   query and returns every record ([doc search-syntax]: "the query is ignored and all results are returned";
//!   [V p05, p07 V48, p10]: `bogus_field:`, `Email:` (field names are case-sensitive), `tags:` on customers,
//!   `inventory_total` on variants); Flowcal does the same and adds a warning that the run and `check` print. A root
//!   with no field table here (collections, companies, discounts...) has no "unknown": any field beyond the common
//!   ones is not covered.
//! - A malformed date fails the step as on Flow: "Hydration query failed: Invalid timestamp for query filter
//!   `created_at`. (BAD_REQUEST)" [V p08a].
//! - `id:` takes the numeric id (ranges too); a full GID matches nothing [V p06].

use crate::{error, not_covered, time, Result};
use serde_json::Value;

/// A searched list: the matches sorted, cut to `first`, and the warnings (a query ignored).
pub struct Found {
    pub items: Vec<Value>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Open,
    Close,
    Or,
    And,
    Not,
    Word(String),
}

/// The query's tokens: words where quoted parts may hold spaces, `(` before a word, `)` after it, `-` before a word
/// as NOT, and the keywords OR, AND, NOT (upper case, as Shopify writes them).
fn tokens(q: &str) -> Vec<Tok> {
    let mut words = vec![];
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in q.chars() {
        match quote {
            Some(qc) => {
                cur.push(ch);
                if ch == qc {
                    quote = None;
                }
            }
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                }
                cur.push(ch);
            }
        }
    }
    if !cur.is_empty() {
        words.push(cur);
    }
    let mut out = vec![];
    for w in words {
        let mut w = w.as_str();
        loop {
            if let Some(r) = w.strip_prefix('(') {
                out.push(Tok::Open);
                w = r;
            } else if let Some(r) = w.strip_prefix('-').filter(|r| !r.is_empty()) {
                out.push(Tok::Not);
                w = r;
            } else {
                break;
            }
        }
        let mut closes = 0;
        while let Some(r) = w.strip_suffix(')') {
            // A `)` inside quotes stays: only count it when the quotes before it are balanced.
            if r.matches('\'').count() % 2 == 1 || r.matches('"').count() % 2 == 1 {
                break;
            }
            closes += 1;
            w = r;
        }
        match w {
            "" => {}
            "OR" => out.push(Tok::Or),
            "AND" => out.push(Tok::And),
            "NOT" => out.push(Tok::Not),
            _ => out.push(Tok::Word(w.to_string())),
        }
        out.extend(std::iter::repeat_n(Tok::Close, closes));
    }
    out
}

#[derive(Debug)]
enum Node {
    All,
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
    Word(String),
}

struct Parser {
    toks: Vec<Tok>,
    at: usize,
    depth: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.at)
    }
    /// Terms joined by AND or a space, up to the end or the `)` of the current group.
    fn and(&mut self) -> Node {
        let mut items = vec![];
        while let Some(t) = self.peek() {
            match t {
                Tok::Close if self.depth > 0 => break,
                Tok::Close | Tok::And | Tok::Or => self.at += 1,
                _ => items.push(self.or()),
            }
        }
        if items.len() == 1 { items.pop().expect("one") } else { Node::And(items) }
    }
    fn or(&mut self) -> Node {
        let mut items = vec![self.unary()];
        while self.peek() == Some(&Tok::Or) {
            self.at += 1;
            match self.peek() {
                None | Some(Tok::Close) | Some(Tok::And) | Some(Tok::Or) => break,
                _ => items.push(self.unary()),
            }
        }
        if items.len() == 1 { items.pop().expect("one") } else { Node::Or(items) }
    }
    fn unary(&mut self) -> Node {
        match self.peek().cloned() {
            Some(Tok::Not) => {
                self.at += 1;
                match self.peek() {
                    None | Some(Tok::Close) => Node::All,
                    _ => Node::Not(Box::new(self.unary())),
                }
            }
            Some(Tok::Open) => {
                self.at += 1;
                self.depth += 1;
                let n = self.and();
                self.depth -= 1;
                if self.peek() == Some(&Tok::Close) {
                    self.at += 1;
                }
                n
            }
            Some(Tok::Word(w)) => {
                self.at += 1;
                Node::Word(w)
            }
            _ => {
                self.at += 1;
                Node::All
            }
        }
    }
}

type Pred<'a> = Box<dyn Fn(&Value) -> bool + 'a>;

/// How a field is read on a root.
#[derive(Clone, Copy)]
enum How {
    /// A date at this key.
    Date(&'static str),
    /// A number at this pointer.
    Num(&'static str),
    /// The numeric id of the GID at this pointer: equal, or a range; a GID as the value matches nothing [V p06].
    Id(&'static str),
    /// Text at this pointer, case-insensitive, `*` for a prefix.
    Text(&'static str),
    /// Text with or without a leading `#` (orders' name).
    Name,
    /// An enum at this pointer, compared lower case, `a,b` for either.
    Enum(&'static str),
    Tag,
    TagNot,
    OrderStatus,
    FulfillmentStatus,
    /// A product's variants' skus (the store's variants of the product, and any it embeds).
    ProductSku,
    /// The root knows the field; Flowcal does not model it.
    NotModelled,
}

/// The fields of a root: Some(how) when the root knows it (NotModelled included), None when the root does not.
/// Roots without a table answer `Err(())`: not known either way.
fn field(kind: &str, f: &str) -> std::result::Result<Option<How>, ()> {
    use How::*;
    let common = |f: &str| match f {
        "id" => Some(Id("/id")),
        "created_at" => Some(Date("createdAt")),
        "updated_at" => Some(Date("updatedAt")),
        "tag" => Some(Tag),
        "tag_not" => Some(TagNot),
        _ => None,
    };
    let how = match kind {
        // [doc .../queries/products]; status, inventory_total, tag_not, sku [V p02, p03, p04, p08].
        "products" => match f {
            "status" => Some(Enum("/status")),
            "inventory_total" => Some(Num("/totalInventory")),
            "sku" => Some(ProductSku),
            "barcode" | "bundles" | "category_id" | "collection_id" | "combined_listing_role" | "delivery_profile_id" | "error_feedback" | "gift_card" | "handle"
            | "has_only_composites" | "has_only_default_variant" | "has_variant_with_components" | "is_price_reduced" | "out_of_stock_somewhere" | "price"
            | "product_configuration_owner" | "product_publication_status" | "product_type" | "publication_ids" | "publishable_status" | "published_at"
            | "published_status" | "title" | "vendor" | "variant_id" | "variant_title" => Some(NotModelled),
            _ => common(f),
        },
        // [doc .../queries/productVariants]; inventory_quantity, sku (prefix), product_id [V p02, p09, p11].
        // inventory_total is not a variant field [V p07 V48]; created_at is not one either (the sort key is refused,
        // [V p01]) [I for the filter].
        "productVariants" => match f {
            "inventory_quantity" => Some(Num("/inventoryQuantity")),
            "sku" => Some(Text("/sku")),
            "product_id" => Some(Id("/product/id")),
            "id" => Some(Id("/id")),
            "updated_at" => Some(Date("updatedAt")),
            "tag" => Some(Tag),
            "tag_not" => Some(TagNot),
            "barcode" | "collection" | "delivery_profile_id" | "exclude_composite" | "exclude_variants_with_components" | "gift_card" | "inventory_item_id"
            | "location_id" | "managed" | "managed_by" | "option1" | "option2" | "option3" | "product_ids" | "product_publication_status" | "product_status"
            | "product_type" | "publication_ids" | "published_status" | "requires_components" | "taxable" | "title" | "vendor" => Some(NotModelled),
            _ => None,
        },
        // [doc .../queries/orders]; financial_status, fulfillment_status, name, customer_id, status [V p02, p03, p04,
        // p07, p11].
        "orders" => match f {
            "financial_status" => Some(Enum("/displayFinancialStatus")),
            "fulfillment_status" => Some(FulfillmentStatus),
            "status" => Some(OrderStatus),
            "name" => Some(Name),
            "customer_id" => Some(Id("/customer/id")),
            "email" => Some(Text("/email")),
            "processed_at" => Some(Date("processedAt")),
            "cart_token" | "channel" | "channel_id" | "chargeback_status" | "checkout_token" | "confirmation_number" | "credit_card_last4" | "current_total_price"
            | "delivery_method" | "discount_code" | "fraud_protection_level" | "fulfillment_location_id" | "gateway" | "location_id" | "payment_id"
            | "payment_provider_id" | "po_number" | "reference_location_id" | "return_status" | "risk_level" | "sales_channel" | "sku" | "source_identifier"
            | "source_name" | "subtotal_line_items_quantity" | "test" | "total_weight" => Some(NotModelled),
            _ => common(f),
        },
        // [doc .../queries/customers]; customer_date, orders_count [V p04, p07, p08]. `created_at` kept as the
        // creation date [I]. email_marketing_state is in Flow's templates; its semantics are not seen: not modelled.
        "customers" => match f {
            "customer_date" => Some(Date("createdAt")),
            "orders_count" => Some(Num("/numberOfOrders")),
            "email" => Some(Text("/email")),
            "accepts_marketing" | "country" | "email_marketing_state" | "first_name" | "last_abandoned_order_date" | "last_name" | "order_date" | "phone"
            | "state" | "total_spent" | "sms_marketing_state" => Some(NotModelled),
            _ => common(f),
        },
        // [doc .../queries/draftOrders]: status open, invoice_sent, completed.
        "draftOrders" => match f {
            "status" => Some(Enum("/status")),
            "customer_id" => Some(Id("/customer/id")),
            "source" => Some(NotModelled),
            _ => common(f),
        },
        // No field table: the common fields (and email), anything else is not covered.
        _ => match f {
            "email" => Some(Text("/email")),
            "status" if kind == "fulfillmentOrders" => Some(Enum("/status")),
            // Dates [doc .../queries/giftCards, .../queries/cashTrackingSessions], compared as the other dates.
            "expires_on" if kind == "giftCards" => Some(Date("expiresOn")),
            "opening_time" if kind == "cashTrackingSessions" => Some(Date("openingTime")),
            _ => return common(f).map(Some).ok_or(()),
        },
    };
    Ok(how)
}

/// A number from a JSON number or a numeric text.
fn num(v: Option<&Value>) -> Option<f64> {
    v.and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok())))
}

fn cmp<T: PartialOrd>(op: &str, a: T, b: T) -> bool {
    match op {
        ">" => a > b,
        "<" => a < b,
        ">=" => a >= b,
        "<=" => a <= b,
        _ => a == b,
    }
}

/// The trailing number of a GID (or a number).
fn gid_num(s: &str) -> Option<i64> {
    s.rsplit('/').next()?.split('?').next()?.parse().ok()
}

/// The text after the colon: (comparator, value without its quotes, quoted).
fn value_of(rest: &str) -> (&'static str, String) {
    let (op, raw) = [">=", "<=", ">", "<"].iter().find(|o| rest.starts_with(**o)).map_or(("=", rest), |o| (*o, &rest[o.len()..]));
    let v = raw.strip_prefix(['\'', '"']).unwrap_or(raw);
    let v = v.strip_suffix(['\'', '"']).unwrap_or(v);
    (op, v.to_string())
}

enum Compiled<'a> {
    Pred(Pred<'a>),
    /// The root does not know the field: the query is ignored.
    Unknown(String),
}

struct Ctx<'a> {
    kind: &'a str,
    now: i64,
    variants: &'a [&'a Value],
    unknown: Vec<String>,
}

impl<'a> Ctx<'a> {
    fn relative(&self, v: &str) -> Option<i64> {
        // Relative dates: today, yesterday, now, -7d (h, d, w, m, y) from the store's clock [V p09: `-12d`].
        let now = self.now;
        let day = 86_400_000;
        match v {
            "today" => return Some(now.div_euclid(day) * day),
            "yesterday" => return Some((now.div_euclid(day) - 1) * day),
            "now" => return Some(now),
            _ => {}
        }
        let r = v.strip_prefix('-')?;
        let (n, u) = r.split_at(r.len().checked_sub(1)?);
        let n: i64 = n.parse().ok()?;
        Some(match u {
            "h" => now - n * 3_600_000,
            "d" => now - n * day,
            "w" => now - 7 * n * day,
            "m" => time::add_months(now, -n),
            "y" => time::add_months(now, -12 * n),
            _ => return None,
        })
    }

    fn term(&mut self, word: &str) -> Result<Compiled<'a>> {
        let parsed = word.split_once(':').filter(|(f, _)| !f.is_empty() && f.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.'));
        let Some((f, rest)) = parsed else {
            // Free text: anywhere in the record [I: Shopify's default field differs per root].
            let needle = word.trim_matches(['\'', '"']).to_lowercase();
            return Ok(Compiled::Pred(Box::new(move |r: &Value| r.to_string().to_lowercase().contains(&needle))));
        };
        let kind = self.kind;
        let how = match field(kind, f) {
            Ok(Some(h)) => h,
            Ok(None) => return Ok(Compiled::Unknown(f.to_string())),
            Err(()) => return not_covered(format!("search field {f} on {kind}")),
        };
        let (op, v) = value_of(rest);
        if v.is_empty() {
            // An empty value (a Liquid variable that rendered nothing): Flow's answer is not seen [I].
            return not_covered(format!("search field {f} with an empty value on {kind}"));
        }
        let only_eq = |what: &str| if op == "=" { Ok(()) } else { not_covered(format!("search field {f} with {op} ({what}) on {kind}")) };
        let lower = v.to_lowercase();
        let pred: Pred<'a> = match how {
            How::NotModelled => return not_covered(format!("search field {f} on {kind}")),
            How::Date(key) => {
                let Some(t) = time::parse(&v).or_else(|| self.relative(&v)) else {
                    return error(format!("Hydration query failed: Invalid timestamp for query filter `{f}`. (BAD_REQUEST)"));
                };
                Box::new(move |r: &Value| r.get(key).and_then(Value::as_str).and_then(time::parse).is_some_and(|a| cmp(op, a, t)))
            }
            How::Num(ptr) => {
                let Ok(n) = v.parse::<f64>() else { return not_covered(format!("search field {f}: \"{v}\" is not a number")) };
                Box::new(move |r: &Value| num(r.pointer(ptr)).is_some_and(|a| cmp(op, a, n)))
            }
            How::Id(ptr) => {
                if v.starts_with("gid://") {
                    // A full GID matches nothing [V p06 P0, V1].
                    Box::new(|_: &Value| false)
                } else {
                    let Ok(n) = v.parse::<i64>() else { return not_covered(format!("search field {f}: \"{v}\" is not a numeric id")) };
                    let alt = if ptr == "/product/id" { Some("/productId") } else { None };
                    Box::new(move |r: &Value| {
                        let id = r.pointer(ptr).or_else(|| alt.and_then(|a| r.pointer(a))).and_then(Value::as_str).and_then(gid_num);
                        id.is_some_and(|a| cmp(op, a, n))
                    })
                }
            }
            How::Text(ptr) => {
                only_eq("text")?;
                let m = matcher(&lower);
                Box::new(move |r: &Value| r.pointer(ptr).and_then(Value::as_str).is_some_and(|s| m(s)))
            }
            How::Name => {
                only_eq("text")?;
                let bare = lower.trim_start_matches('#').to_string();
                Box::new(move |r: &Value| r.get("name").and_then(Value::as_str).is_some_and(|s| s.to_lowercase().trim_start_matches('#') == bare))
            }
            How::Enum(ptr) => {
                only_eq("enum")?;
                let want: Vec<String> = lower.split(',').map(str::to_string).collect();
                Box::new(move |r: &Value| r.pointer(ptr).and_then(Value::as_str).is_some_and(|s| want.contains(&s.to_lowercase())))
            }
            How::Tag | How::TagNot => {
                only_eq("tag")?;
                let not = matches!(how, How::TagNot);
                Box::new(move |r: &Value| {
                    let has = r.get("tags").and_then(Value::as_array).is_some_and(|t| t.iter().any(|x| x.as_str().is_some_and(|x| x.to_lowercase() == lower)));
                    has != not
                })
            }
            How::OrderStatus => {
                only_eq("enum")?;
                // open: not closed, not cancelled; closed; cancelled; not_closed [doc .../queries/orders].
                let closed = |r: &Value| r.get("closed").and_then(Value::as_bool).unwrap_or(false) || r.get("closedAt").is_some_and(|x| !x.is_null());
                let cancelled = |r: &Value| r.get("cancelledAt").is_some_and(|x| !x.is_null());
                match lower.as_str() {
                    "open" => Box::new(move |r: &Value| !closed(r) && !cancelled(r)),
                    "closed" => Box::new(move |r: &Value| closed(r)),
                    "cancelled" => Box::new(move |r: &Value| cancelled(r)),
                    "not_closed" => Box::new(move |r: &Value| !closed(r)),
                    _ => return not_covered(format!("search field status:{v} on orders")),
                }
            }
            How::FulfillmentStatus => {
                only_eq("enum")?;
                // The DisplayFulfillmentStatus value, lower case; shipped, unshipped and partial as their synonyms
                // [doc .../queries/orders]; `any` every order.
                let want = match lower.as_str() {
                    "shipped" => "fulfilled".to_string(),
                    "unshipped" => "unfulfilled".to_string(),
                    "partial" => "partially_fulfilled".to_string(),
                    other => other.to_string(),
                };
                if want == "any" {
                    Box::new(|_: &Value| true)
                } else {
                    Box::new(move |r: &Value| r.get("displayFulfillmentStatus").and_then(Value::as_str).is_some_and(|s| s.to_lowercase() == want))
                }
            }
            How::ProductSku => {
                only_eq("text")?;
                let m = matcher(&lower);
                let variants = self.variants;
                Box::new(move |r: &Value| {
                    let id = r.get("id").and_then(Value::as_str);
                    let embedded = r.pointer("/variants/nodes").or_else(|| r.get("variants")).and_then(Value::as_array).into_iter().flatten();
                    let stored = variants.iter().copied().filter(|v| v.pointer("/product/id").or_else(|| v.get("productId")).and_then(Value::as_str) == id && id.is_some());
                    embedded.chain(stored).any(|v| v.get("sku").and_then(Value::as_str).is_some_and(|s| m(s)))
                })
            }
        };
        Ok(Compiled::Pred(pred))
    }

    fn compile(&mut self, n: &Node) -> Result<Pred<'a>> {
        Ok(match n {
            Node::All => Box::new(|_: &Value| true),
            Node::Word(w) => match self.term(w)? {
                Compiled::Pred(p) => p,
                Compiled::Unknown(f) => {
                    self.unknown.push(f);
                    Box::new(|_: &Value| true)
                }
            },
            Node::Not(x) => {
                let p = self.compile(x)?;
                Box::new(move |r: &Value| !p(r))
            }
            Node::And(xs) => {
                let ps = xs.iter().map(|x| self.compile(x)).collect::<Result<Vec<_>>>()?;
                Box::new(move |r: &Value| ps.iter().all(|p| p(r)))
            }
            Node::Or(xs) => {
                let ps = xs.iter().map(|x| self.compile(x)).collect::<Result<Vec<_>>>()?;
                Box::new(move |r: &Value| ps.iter().any(|p| p(r)))
            }
        })
    }
}

/// Case-insensitive equality, or a prefix match when the value ends in `*` [V p09 V3: `sku:sku*`].
fn matcher(lower: &str) -> impl Fn(&str) -> bool {
    let (prefix, v) = match lower.strip_suffix('*') {
        Some(p) => (true, p.to_string()),
        None => (false, lower.to_string()),
    };
    move |s: &str| {
        let s = s.to_lowercase();
        if prefix { s.starts_with(&v) } else { s == v }
    }
}

/// JavaScript's `<` on two JSON values, as Node 0.1's sort uses it: strings by UTF-16 units, numbers by value,
/// anything else unordered (Equal).
fn js_order(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering::Equal;
    match (a, b) {
        (Value::String(x), Value::String(y)) => x.encode_utf16().cmp(y.encode_utf16()),
        (Value::Number(x), Value::Number(y)) => x.as_f64().partial_cmp(&y.as_f64()).unwrap_or(Equal),
        _ => Equal,
    }
}

/// The field a sort key sorts by on a root.
fn sort_field(kind: &str, sort_key: &str) -> Result<&'static str> {
    let key = sort_key.to_ascii_uppercase();
    if kind == "productVariants" && key == "CREATED_AT" {
        // Refused at save by Flow (CONFIG_FIELD_FETCH_SORT_KEYS_INCOMPATIBILITY) [V p01's first save].
        return error("Get product variant data cannot be sorted by Created at");
    }
    Ok(match key.as_str() {
        "UPDATED_AT" => "updatedAt",
        "CREATED_AT" => "createdAt",
        "ID" => "id",
        "NAME" => "name",
        "TITLE" => "title",
        "PROCESSED_AT" => "processedAt",
        "EMAIL" => "email",
        "NUMBER" => "number",
        "RELEVANCE" => "id",
        // The sort keys Flow's templates use beyond those [V templates; the field each sorts by I].
        "FULL_TITLE" => "displayName",
        "CUSTOMER_NAME" => "customer.displayName",
        "TOTAL_PRICE" => "totalPriceSet.shopMoney.amount",
        "INVENTORY_TOTAL" => "totalInventory",
        "PRODUCT_TYPE" => "productType",
        "VENDOR" => "vendor",
        "SKU" => "sku",
        "PUBLISHED_AT" => "publishedAt",
        "EXPIRES_ON" => "expiresOn",
        "OPENING_TIME" => "openingTime",
        "FULFILL_BY" => "fulfillBy",
        "STARTS_AT" => "startsAt",
        "ENDS_AT" => "endsAt",
        "TYPE" => "type",
        "AMOUNT_SPENT" => "amountSpent.amount",
        "BALANCE" => "balance.amount",
        "DISPLAY_NAME" => "displayName",
        "POSITION" => "position",
        _ => return not_covered(format!("sort key {sort_key}")),
    })
}

/// Searches `list` (the records of root `kind`): the matches of `query`, sorted by `sort_key`, at most `first`.
/// `variants`: the store's product variants (a product's `sku:`); `now`: the store's clock, in ms.
pub fn search(list: Vec<&Value>, variants: &[&Value], kind: &str, query: &str, sort_key: &str, reverse: bool, first: i64, now: i64) -> Result<Found> {
    let mut p = Parser { toks: tokens(query), at: 0, depth: 0 };
    let tree = p.and();
    let mut ctx = Ctx { kind, now, variants, unknown: vec![] };
    let pred = ctx.compile(&tree)?;
    let key = sort_field(kind, sort_key)?;
    let mut warnings = vec![];
    let keep: Box<dyn Fn(&Value) -> bool> = if ctx.unknown.is_empty() {
        pred
    } else {
        let fields = ctx.unknown.iter().map(|f| format!("\"{f}\"")).collect::<Vec<_>>().join(", ");
        warnings.push(format!("search: {kind} has no search field {fields}: Flow ignores the query \"{query}\" and returns every record"));
        Box::new(|_: &Value| true)
    };
    let get = |r: &Value| key.split('.').try_fold(r, |v, k| v.get(k)).cloned().unwrap_or(Value::Null);
    let mut items: Vec<Value> = list.into_iter().filter(|r| keep(r)).cloned().collect();
    items.sort_by(|a, b| js_order(&get(a), &get(b)));
    if reverse {
        items.reverse();
    }
    items.truncate(first.max(0) as usize);
    Ok(Found { items, warnings })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ids(kind: &str, data: &[Value], q: &str) -> Result<Vec<i64>> {
        let list: Vec<&Value> = data.iter().collect();
        Ok(search(list, &[], kind, q, "ID", false, 100, 0)?.items.iter().filter_map(|r| r["id"].as_str().and_then(gid_num)).collect())
    }

    #[test]
    fn or_binds_tighter_than_and() {
        let p = |id: i64, tags: &[&str], status: &str| json!({ "id": format!("gid://shopify/Product/{id}"), "tags": tags, "status": status });
        let data = [p(1, &["Premium"], "ACTIVE"), p(2, &["Premium"], "ARCHIVED"), p(3, &["sample"], "UNLISTED")];
        assert_eq!(ids("products", &data, "tag:Premium OR tag:sample AND status:active").unwrap(), vec![1]);
        assert_eq!(ids("products", &data, "(tag:Premium OR tag:sample) AND status:active").unwrap(), vec![1]);
        assert_eq!(ids("products", &data, "(tag:Premium").unwrap(), vec![1, 2]);
        assert_eq!(ids("products", &data, "-tag:sample NOT status:archived").unwrap(), vec![1]);
        assert_eq!(ids("products", &data, "id:gid://shopify/Product/1 OR id:3").unwrap(), vec![3]);
        assert_eq!(ids("products", &data, "id:>=2").unwrap(), vec![2, 3]);
        assert!(matches!(ids("products", &data, "title:x"), Err(crate::FlowError::NotCovered(_))));
        assert!(matches!(ids("products", &data, "created_at:>nope"), Err(crate::FlowError::Error(_))));
        assert_eq!(ids("products", &data, "bogus:1 AND status:active").unwrap(), vec![1, 2, 3]);
    }
}
