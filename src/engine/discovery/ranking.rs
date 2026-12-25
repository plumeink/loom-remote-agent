//! Discovery ranks only the caller's already reauthorized directory. A match
//! selects a signature for display, never a destination for execution.
use super::{deferred, discovery_action, routing::Group, workspace_entry};
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

type Hit<'a> = (&'a Group<'a>, &'a Value);

fn strict<'a>(
    family: &Group<'a>,
    query: &str,
    terms: &[&str],
) -> Option<((bool, bool, bool), &'a Value)> {
    let mut best = None;
    for tool in &family.members {
        let mut fields = family.name.to_lowercase();
        for f in [
            "id",
            "toolset",
            "description",
            "target",
            "host_name",
            "host_os",
        ] {
            if let Some(v) = tool[f].as_str() {
                fields.push(' ');
                fields.push_str(&v.to_lowercase());
            }
        }
        if let Some(w) = workspace_entry(tool) {
            fields.push_str(" workspace ");
            fields.push_str(&w.to_string().to_lowercase());
        }
        if let Some(host) = tool["binding"]["host"].as_str() {
            fields.push(' ');
            fields.push_str(&host.to_lowercase());
        }
        let topic = tool["toolset_description"]
            .as_str()
            .unwrap_or_default()
            .to_lowercase();
        if !terms
            .iter()
            .all(|t| fields.contains(t) || topic.contains(t))
        {
            continue;
        }
        let score = (
            !family.name.eq_ignore_ascii_case(&query),
            !terms.iter().all(|term| fields.contains(term)),
            !(tool["binding"]["workspace"].is_object() && discovery_action(tool)),
        );
        if best.is_none_or(|(v, _)| score < v) {
            best = Some((score, *tool));
        }
    }
    best
}

pub(super) fn rank<'a>(
    groups: &'a [Group<'a>],
    query: &str,
    pinned: &[Value],
) -> (Vec<Hit<'a>>, bool) {
    let terms: Vec<_> = query.split_whitespace().collect();
    let mut exact = groups
        .iter()
        .filter_map(|g| strict(g, query, &terms).map(|(score, t)| ((score, &g.name), (g, t))))
        .collect::<Vec<_>>();
    if !exact.is_empty() || terms.len() < 2 {
        exact.sort_unstable_by_key(|x| x.0);
        return (exact.into_iter().map(|(_, hit)| hit).collect(), false);
    }
    let hits = related(groups, &terms, pinned);
    let partial = !hits.is_empty();
    (hits, partial)
}

// Only explicit labels participate in scope matching. Do not search private
// bindings, settings, or arbitrary schema text for approximate matches.
fn labels(t: &Value) -> impl Iterator<Item = &str> {
    [
        &t["target"],
        &t["host_name"],
        &t["host_os"],
        &t["binding"]["host"],
        &t["binding"]["workspace"]["alias"],
        &t["binding"]["managed"]["name"],
        &t["binding"]["package"],
        &t["toolset"],
    ]
    .into_iter()
    .filter_map(Value::as_str)
    .flat_map(str::split_whitespace)
}

fn related<'a>(groups: &'a [Group<'a>], terms: &[&str], pinned: &[Value]) -> Vec<Hit<'a>> {
    // A revoked host label still restricts the query. Never reinterpret it
    // as a soft keyword and suggest a different machine after revocation.
    let selectors: HashSet<_> = pinned
        .iter()
        .flat_map(labels)
        .map(str::to_lowercase)
        .collect();
    let (filters, words): (HashSet<_>, HashSet<_>) = terms
        .iter()
        .copied()
        .partition(|w| w.contains('/') || selectors.contains(*w));
    if words.len() < 2 {
        return vec![];
    }
    // Stable iteration also breaks ties when a signature has multiple routes.
    let mut scopes = BTreeMap::<_, Vec<Hit>>::new();
    for g in groups {
        for &t in &g.members {
            if t["source"] != "oi" && !deferred(t) {
                continue;
            }
            let Some(set) = t["toolset"].as_str() else {
                continue;
            };
            if !filters
                .iter()
                .all(|w| labels(t).any(|s| s.to_lowercase() == *w))
            {
                continue;
            }
            scopes
                .entry((t["source"].as_str(), set, t["target"].as_str()))
                .or_default()
                .push((g, t));
        }
    }
    let mut best = HashMap::new();
    for members in scopes.values() {
        let mut covered = HashSet::new();
        let mut matches = Vec::new();
        let mut matched_actions = 0;
        for &(g, t) in members {
            let text = format!(
                "{} {}",
                g.name,
                t["description"].as_str().unwrap_or_default()
            )
            .to_lowercase();
            let mut score = 0;
            for &word in &words {
                if text.contains(word) {
                    covered.insert(word);
                    score += 1;
                }
            }
            matched_actions += usize::from(score > 0);
            matches.push((g, t, score));
        }
        // A single common word or a host name alone cannot justify a result.
        if covered.len() < 2 || matched_actions < 2 {
            continue;
        }
        for (g, t, score) in matches {
            // Include the rest of an explicitly named app/group after the
            // keyword hits. An implicit match only returns relevant actions.
            if score == 0
                && ![&t["binding"]["package"], &t["toolset"]]
                    .iter()
                    .filter_map(|v| v.as_str())
                    .any(|s| filters.contains(s.to_lowercase().as_str()))
            {
                continue;
            }
            let rank = Reverse((covered.len(), score));
            let old = best.entry(&g.name).or_insert((rank, (g, t)));
            if rank < old.0 {
                *old = (rank, (g, t));
            }
        }
    }
    let mut hits = best.into_values().collect::<Vec<_>>();
    hits.sort_unstable_by_key(|(rank, (g, _))| (*rank, &g.name));
    hits.into_iter().map(|(_, hit)| hit).collect()
}
