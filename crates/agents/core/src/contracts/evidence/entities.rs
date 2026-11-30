use super::{Category, Snapshot};
use std::collections::BTreeMap;

pub struct Entity {
    pub key: String,
    pub name: String,
    pub details: Vec<String>,
    pub calls: Vec<usize>,
    pub children: Vec<String>,
    pub first_seen: u64,
    pub assignment: String,
    pub messages: Vec<(String, String)>,
    pub mcp_messages: Vec<usize>,
}
fn ensure<'a>(entities: &'a mut BTreeMap<String, Entity>, key: &str, name: &str) -> &'a mut Entity {
    entities.entry(key.into()).or_insert_with(|| Entity {
        key: key.into(),
        name: name.into(),
        details: Vec::new(),
        calls: Vec::new(),
        children: Vec::new(),
        first_seen: 0,
        assignment: String::new(),
        messages: Vec::new(),
        mcp_messages: Vec::new(),
    })
}
fn server(tool: &str) -> &str {
    tool.strip_prefix("mcp__")
        .and_then(|s| s.split_once("__").map(|(server, _)| server))
        .unwrap_or(tool)
}
fn link(entities: &mut BTreeMap<String, Entity>, from: &str, to: &str) {
    if let Some(parent) = entities.get_mut(from)
        && !parent.children.iter().any(|child| child == to)
    {
        parent.children.push(to.into());
    }
}
impl Snapshot {
    pub fn entities(&self, category: Category) -> Vec<Entity> {
        let canonical = |id: &str| self.canonical_agent(id);
        let mut entities = BTreeMap::new();
        for entry in self.rows(category) {
            let (key, name) = match category {
                Category::Agents => {
                    if let Some(mapping) = self
                        .mappings
                        .iter()
                        .find(|m| m.kind == "a2a" && m.name == entry.name)
                    {
                        (format!("remote:{}", mapping.tool), mapping.name.clone())
                    } else {
                        (
                            format!("agent:{}", canonical(&entry.agent)),
                            entry.agent.clone(),
                        )
                    }
                }
                Category::Mcp => (
                    format!("mcp:{}", server(&entry.name)),
                    server(&entry.name).into(),
                ),
                _ => (entry.name.clone(), entry.name.clone()),
            };
            let entity = ensure(&mut entities, &key, &name);
            entity.details.push(format!(
                "[{}] {} · {} · source: {}",
                entry.evidence.label(),
                entry.name,
                entry.detail,
                entry.source
            ));
        }
        if category == Category::Agents {
            for record in &self.timeline {
                let event = &record.event;
                let key = format!("agent:{}", canonical(&event.agent));
                let entity = ensure(&mut entities, &key, &event.agent);
                if entity.first_seen == 0 {
                    entity.first_seen = record.time;
                }
                if !event.parent_agent.is_empty() {
                    let parent = format!("agent:{}", canonical(&event.parent_agent));
                    ensure(&mut entities, &parent, &event.parent_agent);
                    link(&mut entities, &parent, &key);
                }
            }
        }
        for (index, call) in self.communications.iter().enumerate() {
            if category != Category::Agents && !call.categories.contains(&category) {
                continue;
            }
            let mut keys = Vec::new();
            match category {
                Category::Agents => {
                    let source = format!("agent:{}", canonical(&call.agent));
                    ensure(&mut entities, &source, &call.agent);
                    keys.push(source.clone());
                    if !call.target.is_empty() {
                        let target = format!("agent:{}", canonical(&call.target));
                        ensure(&mut entities, &target, &call.target);
                        link(&mut entities, &source, &target);
                        keys.push(target);
                    }
                    for mapping in self
                        .mappings
                        .iter()
                        .filter(|m| m.kind == "a2a" && m.tool == call.tool)
                    {
                        let target = format!("remote:{}", call.tool);
                        ensure(&mut entities, &target, &mapping.name);
                        link(&mut entities, &source, &target);
                        keys.push(target);
                    }
                }
                Category::Mcp => {
                    if let Some(mapping) =
                        crate::contracts::mcp::hook_mapping(&call.tool, &call.input)
                    {
                        let key = format!("mcp:{}", mapping.server);
                        ensure(&mut entities, &key, &mapping.server);
                        keys.push(key);
                    }
                }
                Category::Skills if !call.skill.is_empty() => {
                    ensure(&mut entities, &call.skill, &call.skill);
                    keys.push(call.skill.clone());
                }
                Category::Knowledge => {
                    for mapping in self
                        .mappings
                        .iter()
                        .filter(|m| m.kind == "rag" && m.tool == call.tool)
                    {
                        ensure(&mut entities, &mapping.name, &mapping.name);
                        keys.push(mapping.name.clone());
                    }
                }
                _ => {}
            }
            keys.sort();
            keys.dedup();
            for key in keys {
                let entity = entities.get_mut(&key).unwrap();
                entity.calls.push(index);
                if entity.first_seen == 0 || call.started < entity.first_seen {
                    entity.first_seen = call.started;
                }
                if category == Category::Agents
                    && !call.target.is_empty()
                    && key == format!("agent:{}", canonical(&call.target))
                    && entity.assignment.is_empty()
                {
                    let parsed = serde_json::from_str::<serde_json::Value>(&call.input).ok();
                    entity.assignment = parsed
                        .as_ref()
                        .and_then(|value| {
                            value
                                .get("prompt")
                                .or_else(|| value.get("message"))
                                .or_else(|| value.get("task"))
                        })
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or(&call.input)
                        .to_owned();
                    if entity.assignment.starts_with("gAAAA") {
                        entity.assignment =
                            "Exact assignment unavailable: provider stored encrypted content."
                                .into();
                    }
                }
            }
        }
        if matches!(category, Category::Mcp | Category::Agents) {
            for (index, message) in self.mcp_messages.iter().enumerate() {
                let (key, name) = if category == Category::Mcp {
                    (
                        format!("mcp:{}", message.frame.server),
                        message.frame.server.clone(),
                    )
                } else {
                    (
                        format!("agent:{}", canonical(&message.agent)),
                        message.agent.clone(),
                    )
                };
                let entity = ensure(&mut entities, &key, &name);
                entity.mcp_messages.push(index);
                if entity.first_seen == 0 || message.time < entity.first_seen {
                    entity.first_seen = message.time;
                }
            }
        }
        if category == Category::Agents {
            for record in &self.agent_records {
                let key = if record.name == "main" {
                    "agent:main".to_owned()
                } else {
                    format!("agent:{}", record.id)
                };
                if let Some(entity) = entities.get_mut(&key) {
                    entity.name = record.name.clone();
                    if !record.assignment.is_empty() {
                        entity.assignment = record.assignment.clone();
                    }
                    entity.messages = record.messages.clone();
                }
                if !record.parent.is_empty() {
                    let parent = if self
                        .agent_records
                        .iter()
                        .any(|parent| parent.id == record.parent && parent.name == "main")
                    {
                        "agent:main".to_owned()
                    } else {
                        format!("agent:{}", record.parent)
                    };
                    if entities.contains_key(&key) {
                        link(&mut entities, &parent, &key);
                    }
                }
            }
        }
        let mut entities: Vec<_> = entities.into_values().collect();
        entities.sort_by(|a, b| {
            (a.calls.is_empty() && a.mcp_messages.is_empty())
                .cmp(&(b.calls.is_empty() && b.mcp_messages.is_empty()))
                .then(a.key.cmp(&b.key))
        });
        entities
    }
}
