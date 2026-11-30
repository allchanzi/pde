use whichkey::{Entry, Keymap};

/// One line of the Space tree: a group when `action` is `None`. The same table
/// feeds which-key, the palette and help, so they cannot disagree.
pub struct Def<A> {
    pub keys: &'static str,
    pub label: &'static str,
    pub action: Option<A>,
    pub synonyms: &'static str,
}

pub fn group<A>(keys: &'static str, label: &'static str) -> Def<A> {
    Def {
        keys,
        label,
        action: None,
        synonyms: "",
    }
}

pub fn act<A>(keys: &'static str, label: &'static str, action: A) -> Def<A> {
    Def {
        keys,
        label,
        action: Some(action),
        synonyms: "",
    }
}

impl<A> Def<A> {
    pub fn also(mut self, synonyms: &'static str) -> Self {
        self.synonyms = synonyms;
        self
    }
}

pub fn keymap<A: Clone>(defs: &[Def<A>]) -> Keymap<A> {
    Keymap::new(level(defs, ""))
}

fn level<A: Clone>(defs: &[Def<A>], prefix: &str) -> Vec<Entry<A>> {
    defs.iter()
        .filter(|d| d.keys.len() == prefix.len() + 1 && d.keys.starts_with(prefix))
        .map(|d| {
            let key = d.keys.chars().last().unwrap_or(' ');
            match &d.action {
                Some(action) => Entry::action(key, d.label, action.clone()),
                None => Entry::group(key, d.label, level(defs, d.keys)),
            }
        })
        .collect()
}

/// Palette label with its group for context, e.g. `Issue: Resolve`.
pub fn palette_label<A>(defs: &[Def<A>], def: &Def<A>) -> String {
    let parent = &def.keys[..def.keys.len() - 1];
    match defs.iter().find(|d| d.action.is_none() && d.keys == parent) {
        Some(group) => format!("{}: {}", group.label, def.label),
        None => def.label.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use whichkey::Step;

    #[test]
    fn builds_nested_tree() {
        let defs = vec![
            group("i", "Issue"),
            act("is", "Resolve", 1),
            act("r", "Refresh", 2),
        ];
        let map = keymap(&defs);
        let mut path = Vec::new();
        assert_eq!(map.press(&mut path, 'i'), Step::Group);
        assert_eq!(map.press(&mut path, 's'), Step::Action(&1));
        assert_eq!(palette_label(&defs, &defs[1]), "Issue: Resolve");
    }
}
