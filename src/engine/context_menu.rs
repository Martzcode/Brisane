//! Menu opened by a right click on the page. Its content depends on what is under the pointer.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextAction {
    OpenLink,
    CopyLink,
    OpenImage,
    CopyImageLink,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Back,
    Forward,
    Reload,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ContextMenuItem {
    pub action: ContextAction,
    pub enabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextMenu {
    /// Where to open the menu in the page viewport, in physical pixels.
    pub x: i32,
    pub y: i32,
    /// Items that belong together, to be separated from the other groups. None is empty.
    pub groups: Vec<Vec<ContextMenuItem>>,
}

/// What is under the pointer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContextTarget {
    pub link: bool,
    pub image: bool,
    pub editable: bool,
    pub selection: bool,
}

impl ContextTarget {
    /// Relevant actions, in the order used by the other browsers. Those about the whole page only
    /// show up when there is nothing more specific to act on.
    pub(super) fn actions(self) -> Vec<Vec<ContextAction>> {
        use ContextAction::*;
        let mut groups = Vec::new();
        if self.link {
            groups.push(vec![OpenLink, CopyLink]);
        }
        if self.image {
            groups.push(vec![OpenImage, CopyImageLink]);
        }
        if self.editable {
            groups.push(vec![Cut, Copy, Paste]);
            groups.push(vec![SelectAll]);
        } else if self.selection {
            groups.push(vec![Copy]);
        }
        if groups.is_empty() {
            groups.push(vec![Back, Forward, Reload]);
            groups.push(vec![SelectAll]);
        }
        groups
    }
}

#[cfg(test)]
mod tests {
    use super::ContextAction::*;
    use super::*;

    #[test]
    fn the_menu_only_has_what_is_relevant() {
        let nothing = ContextTarget::default();
        let link = ContextTarget {
            link: true,
            ..nothing
        };
        for (target, expected) in [
            (nothing, vec![vec![Back, Forward, Reload], vec![SelectAll]]),
            (link, vec![vec![OpenLink, CopyLink]]),
            (
                ContextTarget {
                    image: true,
                    ..link
                },
                vec![vec![OpenLink, CopyLink], vec![OpenImage, CopyImageLink]],
            ),
            (
                ContextTarget {
                    selection: true,
                    ..nothing
                },
                vec![vec![Copy]],
            ),
            (
                ContextTarget {
                    editable: true,
                    selection: true,
                    ..nothing
                },
                vec![vec![Cut, Copy, Paste], vec![SelectAll]],
            ),
        ] {
            assert_eq!(target.actions(), expected, "{target:?}");
        }
    }
}
