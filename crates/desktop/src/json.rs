//! The answers of the core are JSON. These read them without a word when something is not there.
use serde_json::{Map, Value as Json};

pub fn s<'a>(v: &'a Json, name: &str) -> &'a str {
    v[name].as_str().unwrap_or_default()
}
pub fn yes(v: &Json, name: &str) -> bool {
    v[name].as_bool().unwrap_or_default()
}
pub fn n(v: &Json, name: &str) -> u64 {
    v[name].as_u64().unwrap_or_default()
}
pub fn list<'a>(v: &'a Json, name: &str) -> &'a [Json] {
    v[name].as_array().map_or(&[], Vec::as_slice)
}
pub fn strings(v: &Json, name: &str) -> Vec<String> {
    list(v, name).iter().filter_map(Json::as_str).map(str::to_owned).collect()
}

/// Where something is in the inputs of a page: names, or numbers for the items of a list.
pub type Path = Vec<String>;
pub fn at<'a>(v: &'a Json, path: &[String]) -> &'a Json {
    path.iter().fold(v, |v, step| match v {
        Json::Array(_) => step.parse::<usize>().map_or(&Json::Null, |i| &v[i]),
        _ => &v[step.as_str()],
    })
}
/// Null takes it away.
pub fn set(v: &mut Json, path: &[String], new: Json) {
    let Some((step, rest)) = path.split_first() else {
        *v = new;
        return;
    };
    if let Json::Array(list) = v {
        if let Some(item) = step.parse::<usize>().ok().and_then(|i| list.get_mut(i)) {
            set(item, rest, new);
        }
        return;
    }
    if !v.is_object() {
        *v = Json::Object(Map::new());
    }
    let Json::Object(map) = v else { return };
    if rest.is_empty() && new.is_null() {
        map.remove(step);
        return;
    }
    let inner = map.entry(step.clone()).or_insert(Json::Null);
    set(inner, rest, new);
    // A group that nobody filled in is not there.
    if !rest.is_empty() && inner.as_object().is_some_and(Map::is_empty) {
        map.remove(step);
    }
}
/// Without lines that were added and never filled in.
pub fn pruned(v: &Json) -> Json {
    let empty = |v: &Json| v.is_null() || v.as_object().is_some_and(Map::is_empty);
    match v {
        Json::Object(map) => {
            Json::Object(map.iter().map(|(k, v)| (k.clone(), pruned(v))).filter(|(_, v)| !empty(v)).collect())
        }
        Json::Array(list) => Json::Array(list.iter().map(pruned).filter(|v| !empty(v) && v != "").collect()),
        other => other.clone(),
    }
}

/// The core writes without a capital and a full stop.
pub fn sentence(text: &str) -> String {
    let mut c = text.chars();
    let Some(first) = c.next() else { return String::new() };
    let end = if text.ends_with(['.', '!', '?', '…']) { "" } else { "." };
    format!("{}{}{end}", first.to_uppercase(), c.as_str())
}
pub fn capital(text: &str) -> String {
    let mut c = text.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect())
}

/// `2027-01-15T08:00` as "15 Jan 2027, 08:00". A month in words, so that nobody mixes it up with the day.
pub fn moment(local: &str) -> String {
    match hl_core::time::local(local.get(..16).unwrap_or(local)) {
        Some(at) => at.strftime("%-d %b %Y, %H:%M").to_string(),
        None => local.into(),
    }
}
pub fn day(date: &str) -> String {
    hl_core::time::date(date).map_or_else(|| date.into(), |d| d.strftime("%a, %-d %b %Y").to_string())
}
pub fn hour(local: &str) -> String {
    local.get(11..16).unwrap_or(local).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn inputs_are_set_and_taken_away() {
        let path = |p: &str| p.split('/').map(str::to_owned).collect::<Path>();
        let mut v = json!({"list": [{"a": "1"}, ""]});
        set(&mut v, &path("list/0/a"), json!("2"));
        set(&mut v, &path("list/7/a"), json!("no such item"));
        set(&mut v, &path("group/inner/x"), json!("y"));
        assert_eq!(v, json!({"list": [{"a": "2"}, ""], "group": {"inner": {"x": "y"}}}));
        assert_eq!(at(&v, &path("group/inner/x")), "y");
        assert!(at(&v, &path("list/9/a")).is_null());
        set(&mut v, &path("group/inner/x"), Json::Null);
        assert_eq!(pruned(&v), json!({"list": [{"a": "2"}]}));
        assert!(v.get("group").is_none());
    }
    #[test]
    fn words() {
        assert_eq!(moment("2027-01-05T08:00"), "5 Jan 2027, 08:00");
        assert_eq!(day("2027-01-15"), "Fri, 15 Jan 2027");
        assert_eq!(moment("later"), "later");
        assert_eq!(sentence("this is not a date"), "This is not a date.");
    }
}
