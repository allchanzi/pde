//! The Vim leader tree: the single source for dispatch, the which-key popup,
//! the status hint, and the help text.
use whichkey::{Entry, Keymap};

/// Leader actions are command names understood by `vim::command`, except
/// `copy`, which toggles text selection in the active pane.
pub(crate) fn leader(leader: char) -> Keymap<&'static str> {
    let leader = if leader == '\0' { ' ' } else { leader };
    Keymap::new(vec![
        Entry::action(leader, "Actions (search)", "menu"),
        Entry::action('m', "Map", "map"),
        Entry::action('a', "Activity", "activity"),
        Entry::action('g', "Agents", "agents"),
        Entry::action('b', "Agent list beside terminal", "agentbar"),
        Entry::action('t', "Tools (MCP)", "tools"),
        Entry::action('s', "Skills", "skills"),
        Entry::action('k', "Knowledge", "knowledge"),
        Entry::action('w', "Design workflow", "workflow"),
        Entry::action('r', "Back to terminal", "terminal"),
        Entry::action('n', "New session", "new"),
        Entry::action(',', "Settings", "settings"),
        Entry::action('y', "Copy / select text", "copy"),
        Entry::action('?', "Help", "help").also('h'),
        Entry::action('q', "Close / quit", "q"),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_leader_action_is_a_real_command() {
        let keymap = leader(' ');
        let mut seen = 0;
        for key in " magbtskwrn,y?hq".chars() {
            let mut path = Vec::new();
            match keymap.press(&mut path, key) {
                whichkey::Step::Action(action) => {
                    seen += 1;
                    assert!(
                        *action == "copy"
                            || *action == "menu"
                            || crate::app::actions::MENU
                                .iter()
                                .any(|e| e.command == *action)
                            || ["help", "q", "agentbar"].contains(action),
                        "{action}"
                    );
                }
                other => panic!("{key:?}: {other:?}"),
            }
        }
        assert_eq!(seen, 16);
    }

    #[test]
    fn custom_leader_opens_the_menu() {
        let keymap = leader(',');
        let mut path = Vec::new();
        assert_eq!(
            keymap.press(&mut path, ','),
            whichkey::Step::Action(&"menu")
        );
    }
}
