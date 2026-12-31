//! What may be in a folder that goes from one device to another, and where its links may lead.
//!
//! The sender and the recipient judge with the same code, before anything is written.
use alloc::{collections::BTreeMap, string::String, vec, vec::Vec};
use core::cmp::Ordering;

/// The most items in a folder. The folder itself is one of them.
pub const MAX_FOLDER_ITEMS: usize = 100_000;
/// The most names in a path, with the folder's own.
pub const MAX_FOLDER_LEVELS: usize = 64;
/// The longest name of an item, in bytes.
pub const MAX_ITEM_NAME_BYTES: usize = 255;
/// The longest path, in bytes, with the folder's own name. Also the longest path that a link can have.
pub const MAX_ITEM_PATH_BYTES: usize = 800;
/// Systems give up on a path that goes through more links than this. macOS has the lowest limit.
const MAX_LINKS_ON_THE_WAY: u32 = 32;

/// Something in a folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderItem {
    /// The names from the top folder's own to this one's, with `/` between them. Exactly as they were, so
    /// they can mislead. Only make them on a disk if [`Folder::received`] took the folder, inside a new
    /// private one, and the links last.
    pub path: String,
    /// What it is.
    pub kind: ItemKind,
}

/// What an item is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemKind {
    /// A folder. What's in it has items of its own.
    Folder,
    /// A file.
    File {
        /// Its length.
        bytes: u64,
        /// Whether it can be run.
        program: bool,
    },
    /// A link.
    Link {
        /// The path in it, exactly as it is.
        target: String,
    },
}

/// Why a folder can't be sent, or isn't unpacked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefusedFolder {
    /// More than [`MAX_FOLDER_ITEMS`].
    TooManyItems,
    /// More than [`MAX_FOLDER_LEVELS`].
    TooDeep,
    /// A name or path that's too long.
    TooLong,
    /// A name that's empty, `.` or `..`, or has a zero byte in it.
    BadName,
    /// Two items with the same path, or items that aren't in order.
    NotInOrder,
    /// An item that isn't in a folder, such as one "inside" a link, or that's beside the top folder.
    NotInFolder,
    /// A link that doesn't lead to something in the folder.
    LeadsOut,
    /// More bytes than can be counted.
    TooLarge,
    /// A ZIP that isn't exactly what Bound would have written.
    NotOurs,
}

/// A folder in which every name and link was judged. The first item is the folder itself, and each
/// folder comes right before what's in it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder(Vec<FolderItem>);

impl Folder {
    /// Judges what was found on a disk, in any order. Leaves out links that don't lead to something in
    /// the folder, and says how many.
    pub fn found(mut items: Vec<FolderItem>) -> Result<(Self, usize), RefusedFolder> {
        items.sort_unstable_by(|a, b| in_order(&a.path, &b.path));
        let good = Tree::new(&items)?.good_links();
        let before = items.len();
        // A good link only goes through good ones, so what stays is still good.
        let mut good = good.into_iter();
        items.retain(|_| good.next() == Some(true));
        let left_out = before - items.len();
        Ok((Self(items), left_out))
    }

    /// Judges what somebody sent. One bad name or link is enough to refuse all of it.
    pub fn received(items: Vec<FolderItem>) -> Result<Self, RefusedFolder> {
        if Tree::new(&items)?.good_links().contains(&false) {
            return Err(RefusedFolder::LeadsOut);
        }
        Ok(Self(items))
    }

    /// The items, in order.
    pub fn items(&self) -> &[FolderItem] {
        &self.0
    }

    /// The folder's own name.
    pub fn name(&self) -> &str {
        self.0.first().map_or("", |top| &top.path)
    }
}

/// Compares name by name, which puts each folder right before what's in it. That's the order of the bytes
/// if `/` came first, as no name has a zero byte.
fn in_order(a: &str, b: &str) -> Ordering {
    let same = a.bytes().zip(b.bytes()).take_while(|(a, b)| a == b).count();
    let next = |path: &str| path.as_bytes().get(same).map(|byte| if *byte == b'/' { 0 } else { *byte });
    next(a).cmp(&next(b))
}

/// Where a link leads.
#[derive(Clone, Copy, PartialEq)]
enum Lead {
    NotTried,
    /// It's being followed right now. Coming back to it means a circle.
    Underway,
    /// Out of the folder, in a circle, to nothing, or through too many links.
    Nowhere,
    /// To this item, through so many links.
    To(usize, u32),
}

/// A link that's being followed.
struct Walk<'a> {
    link: usize,
    at: usize,
    /// What's left of its path.
    rest: Option<&'a str>,
    links: u32,
}

enum Step {
    Arrived,
    Through(usize),
    Nowhere,
}

/// Items with good names, and how they lie in each other.
struct Tree<'a> {
    items: &'a [FolderItem],
    /// The folder that each item is in. The top one is in itself.
    parents: Vec<usize>,
    names: BTreeMap<(usize, &'a str), usize>,
}

impl<'a> Tree<'a> {
    fn new(items: &'a [FolderItem]) -> Result<Self, RefusedFolder> {
        if items.is_empty() {
            return Err(RefusedFolder::NotInFolder);
        }
        if items.len() > MAX_FOLDER_ITEMS {
            return Err(RefusedFolder::TooManyItems);
        }
        let mut tree = Self { items, parents: Vec::with_capacity(items.len()), names: BTreeMap::new() };
        // The folder that the last item is in, and all above it.
        let mut open: Vec<(usize, &str)> = Vec::new();
        let mut before = None;
        for (index, item) in items.iter().enumerate() {
            let path = item.path.as_str();
            let (above, name) = path.rsplit_once('/').map_or((None, path), |(above, name)| (Some(above), name));
            if path.len() > MAX_ITEM_PATH_BYTES || name.len() > MAX_ITEM_NAME_BYTES {
                return Err(RefusedFolder::TooLong);
            }
            if matches!(name, "" | "." | "..") || name.contains('\0') {
                return Err(RefusedFolder::BadName);
            }
            if before.replace(path).is_some_and(|before| in_order(before, path) != Ordering::Less) {
                return Err(RefusedFolder::NotInOrder);
            }
            while open.last().is_some_and(|(_, folder)| Some(*folder) != above) {
                open.pop();
            }
            let parent = match open.last() {
                Some((folder, _)) => *folder,
                None if index == 0 && above.is_none() && item.kind == ItemKind::Folder => 0,
                None => return Err(RefusedFolder::NotInFolder),
            };
            if open.len() >= MAX_FOLDER_LEVELS {
                return Err(RefusedFolder::TooDeep);
            }
            tree.parents.push(parent);
            if index > 0 {
                tree.names.insert((parent, name), index);
            }
            if item.kind == ItemKind::Folder {
                open.push((index, path));
            }
        }
        Ok(tree)
    }

    fn target(&self, index: usize) -> Option<&'a str> {
        match &self.items.get(index)?.kind {
            ItemKind::Link { target } => Some(target),
            _ => None,
        }
    }

    /// For each item, whether it may stay. Only links that lead nowhere may not.
    fn good_links(&self) -> Vec<bool> {
        // An absolute path leads out, and an empty one to nothing.
        let hopeless = |path: &str| path.is_empty() || path.starts_with('/') || path.contains('\0') || path.len() > MAX_ITEM_PATH_BYTES;
        let lead = |index| if self.target(index).is_some_and(hopeless) { Lead::Nowhere } else { Lead::NotTried };
        let mut leads: Vec<_> = (0..self.items.len()).map(lead).collect();
        for index in 0..self.items.len() {
            if self.target(index).is_some() && leads.get(index) == Some(&Lead::NotTried) {
                self.follow(index, &mut leads);
            }
        }
        leads.iter().map(|lead| *lead != Lead::Nowhere).collect()
    }

    /// Follows a link, and those that it leads through. Each is followed only once, however many lead
    /// there, so a harmful folder can't make this slow.
    fn follow(&self, link: usize, leads: &mut [Lead]) {
        fn set(leads: &mut [Lead], link: usize, lead: Lead) {
            if let Some(place) = leads.get_mut(link) {
                *place = lead;
            }
        }
        set(leads, link, Lead::Underway);
        let mut walks = vec![self.start(link)];
        while let Some(walk) = walks.last_mut() {
            match self.step(walk, leads) {
                Step::Through(link) => {
                    set(leads, link, Lead::Underway);
                    walks.push(self.start(link));
                }
                Step::Arrived => {
                    let (at, links) = (walk.at, walk.links);
                    set(leads, walk.link, Lead::To(at, links));
                    walks.pop();
                    if let Some(outer) = walks.last_mut() {
                        outer.at = at;
                        outer.links += links;
                    }
                }
                // Then all that lead through it lead nowhere too.
                Step::Nowhere => walks.drain(..).for_each(|walk| set(leads, walk.link, Lead::Nowhere)),
            }
        }
    }

    fn start(&self, link: usize) -> Walk<'a> {
        Walk { link, at: self.parents.get(link).copied().unwrap_or(0), rest: self.target(link), links: 1 }
    }

    /// Goes on until the path ends, or comes to a link that wasn't followed yet.
    fn step(&self, walk: &mut Walk<'a>, leads: &[Lead]) -> Step {
        while walk.links <= MAX_LINKS_ON_THE_WAY {
            let Some(rest) = walk.rest else { return Step::Arrived };
            // Something follows, if only a slash, so this must be a folder.
            if self.items.get(walk.at).is_none_or(|item| item.kind != ItemKind::Folder) {
                return Step::Nowhere;
            }
            let (name, rest) = rest.split_once('/').map_or((rest, None), |(name, rest)| (name, Some(rest)));
            walk.rest = rest;
            let place = match name {
                "" | "." => Some(walk.at),
                ".." if walk.at == 0 => None,
                ".." => self.parents.get(walk.at).copied(),
                name => self.names.get(&(walk.at, name)).copied(),
            };
            let Some(place) = place else { return Step::Nowhere };
            if self.target(place).is_none() {
                walk.at = place;
                continue;
            }
            match leads.get(place) {
                Some(Lead::To(at, links)) => (walk.at, walk.links) = (*at, walk.links + links),
                Some(Lead::NotTried) => return Step::Through(place),
                _ => return Step::Nowhere,
            }
        }
        Step::Nowhere
    }
}
