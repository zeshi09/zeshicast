//! The two steps every way of running something shares: the confirmation
//! text and leaving the palette. Kept apart from `run` and `scripts` so both
//! can use them without depending on each other (R8.6).

use super::*;

pub(crate) fn action_confirmation_detail(action: &Action) -> String {
    let value = action.value();
    let what = if value == action.title {
        format!("{}: {}", action.category, action.title)
    } else {
        format!("{}: {}\n{}", action.category, action.title, value)
    };
    match crate::action::verb::confirm_words(action, action.risk).consequence {
        Some(consequence) => format!("{what}\n\n{consequence}"),
        None => what,
    }
}

pub(crate) fn finish_interaction(
    window: &ApplicationWindow,
    hold: &Rc<RefCell<Option<gio::ApplicationHoldGuard>>>,
) {
    if hold.borrow().is_some() {
        window.set_visible(false);
    } else {
        window.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_detail_names_the_value_only_when_it_differs() {
        let same = Action::new("Apps", "Files", ActionKind::Copy("Files".into()), 0);
        assert_eq!(action_confirmation_detail(&same), "Apps: Files");
        let other = Action::new("Shell", "Echo", ActionKind::Copy("echo hi".into()), 0);
        assert_eq!(action_confirmation_detail(&other), "Shell: Echo\necho hi");
    }
}
