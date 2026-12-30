//! The models shown to the person: which ids a session may be set to, and how the list is
//! grouped by provider (the Settings sheet). Pure decisions over what the server said.

use crate::gateway::RouteHealth;
use crate::model::{ModelChoice, ModelEntry, ModelHealth};

/// The models a session may be set to: the session's own `models_available` when the
/// server names them (each with its vision flag), else every model the gateway serves
/// (no vision flag known). The session's current model is always among them (an unknown
/// one shows, so the header never lies).
pub fn choices(available: &[ModelChoice], served: &[ModelEntry], current: Option<&str>) -> Vec<ModelChoice> {
    let mut out: Vec<ModelChoice> = if available.is_empty() { served.iter().map(|m| ModelChoice { id: m.id.clone(), vision: false }).collect() } else { available.to_vec() };
    if let Some(c) = current.filter(|c| !c.is_empty()) {
        if !out.iter().any(|m| m.id == *c) {
            out.push(ModelChoice { id: c.to_owned(), vision: false });
        }
    }
    out
}

/// Whether the session's current model sees images, as far as the lists say.
pub fn sees_images(available: &[ModelChoice], model: Option<&str>) -> bool {
    let Some(m) = model.filter(|m| !m.is_empty()) else { return false };
    available.iter().any(|c| c.id == m && c.vision)
}

/// One provider heading with its models, in the order served. Entries without a provider
/// (today's shape) sit under one heading, `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderGroup {
    pub provider: Option<String>,
    pub models: Vec<ModelEntry>,
}

pub const HEALTHY: &str = "healthy";

pub fn by_provider(served: &[ModelEntry]) -> Vec<ProviderGroup> {
    let mut out: Vec<ProviderGroup> = Vec::new();
    for m in served {
        match out.iter_mut().find(|g| g.provider == m.provider) {
            Some(g) => g.models.push(m.clone()),
            None => out.push(ProviderGroup { provider: m.provider.clone(), models: vec![m.clone()] }),
        }
    }
    out
}

pub fn mark(health: Option<&ModelHealth>) -> Option<String> {
    let h = health?;
    match h.state.as_str() {
        HEALTHY => None,
        "marked" => Some(crate::strings::t("settings.models_sources_all_marked").to_owned()),
        _ => Some(crate::strings::tf("settings.models_sources_marked", &[("n", &h.routes.iter().filter(|r| r.state != HEALTHY).count().to_string()), ("m", &h.routes.len().to_string())])),
    }
}

pub fn route_lines(health: Option<&ModelHealth>) -> Vec<String> {
    match health {
        Some(h) if h.state != HEALTHY => h.routes.iter().map(route_line).collect(),
        _ => Vec::new(),
    }
}

pub fn route_line(route: &RouteHealth) -> String {
    match route.marked_until {
        Some(secs) => crate::strings::tf("settings.models_route_until", &[("route", &route.route), ("state", &route.state), ("time", &crate::strings::clock_secs(secs))]),
        None => crate::strings::tf("settings.models_route", &[("route", &route.route), ("state", &route.state)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_prefer_the_sessions_list_and_keep_the_current_model() {
        let served = [ModelEntry { id: "a".into(), provider: None, health: None }, ModelEntry { id: "b".into(), provider: Some("p".into()), health: None }];
        let c = |id: &str, vision: bool| ModelChoice { id: id.into(), vision };
        let ids = |v: Vec<ModelChoice>| v.into_iter().map(|m| (m.id, m.vision)).collect::<Vec<_>>();
        assert_eq!(ids(choices(&[], &served, Some("b"))), vec![("a".into(), false), ("b".into(), false)]);
        assert_eq!(ids(choices(&[c("x", true)], &served, Some("zzz"))), vec![("x".into(), true), ("zzz".into(), false)], "the session's list wins; an unknown current model still shows");
        assert_eq!(ids(choices(&[c("x", true)], &served, None)), vec![("x".into(), true)]);
        assert_eq!(choices(&[], &[], None).len(), 0);
        // vision: a string entry has no flag, an {id, vision} entry does; the current model's flag is what the header shows
        assert!(sees_images(&[c("x", true), c("y", false)], Some("x")));
        assert!(!sees_images(&[c("x", true), c("y", false)], Some("y")));
        assert!(!sees_images(&[c("x", true)], Some("gone")), "an unknown model is not assumed to see images");
        assert!(!sees_images(&[c("x", true)], None));
        let v: Vec<ModelChoice> = serde_json::from_str(r#"["plain",{"id":"v","vision":true},{"id":"nv"}]"#).unwrap();
        assert_eq!(ids(v.clone()), vec![("plain".into(), false), ("v".into(), true), ("nv".into(), false)]);
        assert!(serde_json::from_str::<Vec<ModelChoice>>(r#"[{"nope":1}]"#).is_err());
    }

    #[test]
    fn providers_group_in_order_with_the_unnamed_first() {
        let served = [
            ModelEntry { id: "a".into(), provider: None, health: None },
            ModelEntry { id: "p1".into(), provider: Some("openai".into()), health: None },
            ModelEntry { id: "p2".into(), provider: Some("openai".into()), health: None },
            ModelEntry { id: "d1".into(), provider: Some("deepseek".into()), health: None },
        ];
        let g = by_provider(&served);
        assert_eq!(g.len(), 3);
        assert_eq!(g[0], ProviderGroup { provider: None, models: vec![ModelEntry { id: "a".into(), provider: None, health: None }] });
        assert_eq!(g[1].models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), vec!["p1", "p2"]);
        assert_eq!(g[2].provider.as_deref(), Some("deepseek"));
    }

    #[test]
    fn a_models_line_says_how_many_of_its_sources_are_marked() {
        let route = |route: &str, state: &str, marked_until: Option<i64>| RouteHealth { route: route.into(), state: state.into(), marked_until, last_call: None };
        let health = |state: &str, routes: Vec<RouteHealth>| Some(ModelHealth { state: state.into(), routes });
        assert_eq!(mark(None), None, "an entry without health shows its name as before");
        assert!(route_lines(None).is_empty());
        assert_eq!(mark(health("healthy", vec![route("zai-a/glm-5.4", "healthy", None)]).as_ref()), None, "a healthy entry carries no marker");
        assert_eq!(route_lines(health("healthy", vec![route("zai-a/glm-5.4", "healthy", None)]).as_ref()), Vec::<String>::new(), "…and no route lines");
        assert_eq!(mark(health("degraded", vec![route("zai-a/glm-5.4", "healthy", None), route("zai-b/glm-5.4", "marked", Some(1))]).as_ref()).as_deref(), Some("· 1 of 2 sources marked"));
        assert_eq!(mark(health("marked", vec![route("zai-a/glm-5.3-flash", "probing", Some(1))]).as_ref()).as_deref(), Some("· all sources marked"), "marked when none of its routes is healthy");
        assert_eq!(mark(health("degraded", vec![route("zai-a/glm-5.4", "healthy", None), route("zai-c/glm-5.4", "probing", Some(1))]).as_ref()).as_deref(), Some("· 1 of 2 sources marked"), "a probing route is a source that is not healthy");
        let lines = route_lines(health("degraded", vec![route("zai-a/glm-5.4", "healthy", None), route("zai-b/glm-5.4", "marked", Some(1_797_230_100)), route("zai-c/glm-5.4", "probing", None)]).as_ref());
        assert_eq!(lines, vec!["zai-a/glm-5.4 · healthy".to_owned(), format!("zai-b/glm-5.4 · marked, until {}", crate::strings::clock_secs(1_797_230_100)), "zai-c/glm-5.4 · probing".to_owned()], "one line per route, in the answer's order; a mark names when it ends");
    }
}
