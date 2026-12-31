//! Which names and links a folder may have.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use bound_domain::{Folder, FolderItem, ItemKind, RefusedFolder};

fn folder(path: &str) -> FolderItem {
    FolderItem { path: path.into(), kind: ItemKind::Folder }
}
fn file(path: &str) -> FolderItem {
    FolderItem { path: path.into(), kind: ItemKind::File { bytes: 1, program: false } }
}
fn link(path: &str, target: &str) -> FolderItem {
    FolderItem { path: path.into(), kind: ItemKind::Link { target: target.into() } }
}

fn refused(items: Vec<FolderItem>, why: RefusedFolder) {
    assert_eq!(Folder::found(items.clone()).err(), Some(why), "found");
    assert_eq!(Folder::received(items).err(), Some(why), "received");
}

/// A folder "top" with a file, a folder with a file, and these links. Says which of the links stay.
fn stay(links: &[(&str, &str)]) -> Vec<bool> {
    let mut items = vec![folder("top"), file("top/file"), folder("top/in"), folder("top/in/deep"), file("top/in/deep/file")];
    items.extend(links.iter().map(|(path, target)| link(path, target)));
    let (good, left_out) = Folder::found(items.clone()).unwrap();
    let stay: Vec<_> = links.iter().map(|(path, _)| good.items().iter().any(|item| item.path == *path)).collect();
    assert_eq!(left_out, stay.iter().filter(|stays| !**stays).count());
    assert_eq!(good.items().len() + left_out, items.len(), "nothing but links is left out");
    // The recipient takes what the sender keeps, and refuses all of it with one bad link.
    assert_eq!(Folder::received(good.items().to_vec()), Ok(good));
    items.sort_by(|a, b| a.path.split('/').cmp(b.path.split('/')));
    assert_eq!(Folder::received(items).is_ok(), left_out == 0);
    stay
}

#[test]
fn a_folder_comes_before_what_is_in_it() {
    let items = vec![file("a/b.txt"), file("a/b/c"), folder("a"), file("a/B"), folder("a/b"), file("a/b-"), file("a/ä")];
    let (found, left_out) = Folder::found(items.clone()).unwrap();
    let paths: Vec<_> = found.items().iter().map(|item| item.path.as_str()).collect();
    assert_eq!((paths, left_out, found.name()), (vec!["a", "a/B", "a/b", "a/b/c", "a/b-", "a/b.txt", "a/ä"], 0, "a"));
    let mut other_way = items;
    other_way.reverse();
    assert_eq!(Folder::found(other_way.clone()).unwrap().0, found);
    assert_eq!(Folder::received(other_way), Err(RefusedFolder::NotInFolder));
    assert_eq!(Folder::received(vec![folder("a"), file("a/c"), file("a/b")]), Err(RefusedFolder::NotInOrder));
}

#[test]
fn bad_names_are_refused() {
    for name in ["", ".", "..", "a\0b", "\0"] {
        refused(vec![folder("top"), file(&format!("top/{name}"))], RefusedFolder::BadName);
        refused(vec![folder("top"), link(&format!("top/{name}"), "x")], RefusedFolder::BadName);
        refused(vec![folder(name)], RefusedFolder::BadName);
    }
    for path in ["top//a", "top/../a", "top/./a", "/top/a", "../a", "other/a", "a", "topp/a", "top/a/b"] {
        assert!(Folder::received(vec![folder("top"), file(path)]).is_err(), "{path}");
        assert!(Folder::found(vec![folder("top"), file(path)]).is_err(), "{path}");
    }
    // These can mislead, but not lead out.
    for name in ["...", ".. ", "a\\b", "..\\..", "C:", "a:b", "\n", "aux", "~", "\u{202E}gpj"] {
        assert!(Folder::received(vec![folder("top"), file(&format!("top/{name}"))]).is_ok(), "{name:?}");
    }
}

#[test]
fn a_path_comes_once_and_lies_in_a_folder() {
    refused(vec![folder("top"), file("top/a"), file("top/a")], RefusedFolder::NotInOrder);
    refused(vec![folder("top"), file("top/a"), folder("top/a")], RefusedFolder::NotInOrder);
    refused(vec![folder("top"), folder("top")], RefusedFolder::NotInOrder);
    refused(vec![folder("top"), file("top/a"), file("top/a/b")], RefusedFolder::NotInFolder);
    refused(vec![folder("top"), folder("top/in"), link("top/l", "in"), file("top/l/b")], RefusedFolder::NotInFolder);
    refused(vec![folder("top"), folder("top2")], RefusedFolder::NotInFolder);
    refused(vec![], RefusedFolder::NotInFolder);
    refused(vec![file("top")], RefusedFolder::NotInFolder);
    refused(vec![link("top", "top")], RefusedFolder::NotInFolder);
}

#[test]
fn links_that_lead_inside_stay() {
    let links = [
        ("top/a", "file"),
        ("top/b", "in/deep/file"),
        ("top/c", "./in//deep/"),
        ("top/d", "a"),
        ("top/e", "c/file"),
        ("top/f", "in/deep/../../e"),
        ("top/g", "."),
        ("top/in/h", "../file"),
        ("top/in/i", "../g/in/deep/file"),
        ("top/in/deep/j", "../.."),
        ("top/in/deep/k", "../../in/deep/j/file"),
    ];
    assert_eq!(stay(&links), [true; 11]);
}

#[test]
fn links_that_lead_anywhere_else_are_left_out() {
    for target in [
        "",
        "/",
        "/etc/passwd",
        "/top/file",
        "..",
        "../top/file",
        "../other",
        "in/../..",
        "in/../../top/file",
        "in/deep/../../../x",
        "nothing",
        "nothing/../file",
        "file/",
        "file/.",
        "file/..",
        "file/x",
        "FILE",
        "in\0",
        "l",
        "l/file",
        "./l",
        "in/../l",
    ] {
        assert_eq!(stay(&[("top/l", target)]), [false], "{target:?}");
    }
    assert_eq!(stay(&[("top/l", &"./".repeat(400))]), [true]);
    assert_eq!(stay(&[("top/l", &"./".repeat(401))]), [false]);
    // Each of them alone looks harmless.
    assert_eq!(stay(&[("top/a", "in/deep"), ("top/b", "a/../../..")]), [true, false]);
    assert_eq!(stay(&[("top/a", "in/deep"), ("top/b", "a/../..")]), [true, true]);
    assert_eq!(stay(&[("top/a", "b"), ("top/b", "c"), ("top/c", "../x"), ("top/d", "a")]), [false; 4]);
    assert_eq!(
        stay(&[("top/a", "b"), ("top/b", "in/deep/c"), ("top/in/deep/c", "../../a"), ("top/d", "file"), ("top/e", "b")]),
        [false, false, false, true, false]
    );
}

#[test]
fn a_link_goes_through_as_many_others_as_systems_allow() {
    let name = |n: usize| format!("top/l{n:03}");
    let chain = |length: usize| -> Vec<_> {
        (0..length).map(|n| (name(n), if n == 0 { "file".into() } else { format!("l{:03}", n - 1) })).collect::<Vec<(String, String)>>()
    };
    for backwards in [false, true] {
        let mut links = chain(40);
        if backwards {
            // The names are tried in order, so now the longest way comes first.
            links = (0..40).map(|n| (name(39 - n), if n == 0 { "file".into() } else { format!("l{:03}", 40 - n) })).collect();
        }
        let links: Vec<_> = links.iter().map(|(path, target)| (path.as_str(), target.as_str())).collect();
        assert_eq!(stay(&links), (0..40).map(|n| n < 32).collect::<Vec<_>>());
    }
    // Links next to each other in one path count too.
    let path = |times: usize| format!("{}file", "self/".repeat(times));
    assert_eq!(stay(&[("top/self", "."), ("top/x", &path(31)), ("top/y", &path(32))]), [true, true, false]);
}

#[test]
fn limits_are_the_same_on_both_sides() {
    let many = |count: usize| -> Vec<_> { [folder("top")].into_iter().chain((1..count).map(|n| file(&format!("top/{n:06}")))).collect() };
    assert_eq!(Folder::found(many(100_000)).unwrap().0.items().len(), 100_000);
    assert!(Folder::received(many(100_000)).is_ok());
    refused(many(100_001), RefusedFolder::TooManyItems);

    let deep = |levels: usize| -> Vec<_> { (1..=levels).map(|n| folder(&vec!["d"; n].join("/"))).collect() };
    assert!(Folder::received(deep(64)).is_ok());
    refused(deep(65), RefusedFolder::TooDeep);

    let named = |bytes: usize| vec![folder("top"), file(&format!("top/{}", "n".repeat(bytes)))];
    assert!(Folder::received(named(255)).is_ok());
    refused(named(256), RefusedFolder::TooLong);
    refused(vec![folder("top"), file(&format!("top/{}", "ü".repeat(128)))], RefusedFolder::TooLong);

    let (a, b, c) = ("a".repeat(255), "b".repeat(255), "c".repeat(255));
    let long = |last: usize| {
        let mut path = String::from("top");
        let mut items = vec![folder("top")];
        for name in [&a, &b, &c] {
            path = format!("{path}/{name}");
            items.push(folder(&path));
        }
        items.push(file(&format!("{path}/{}", "d".repeat(last))));
        items
    };
    assert_eq!(long(28)[4].path.len(), 800);
    assert!(Folder::received(long(28)).is_ok());
    refused(long(29), RefusedFolder::TooLong);
}

/// Links made to take as many steps as possible: long paths that all go through the link before.
#[test]
fn harmful_links_do_not_take_long() {
    let start = std::time::Instant::now();
    let mut items = vec![folder("t"), folder("t/a")];
    let path = "a/../".repeat(158);
    items.extend((2..100_000).map(|n| link(&format!("t/{n:06}"), &format!("{path}{:06}", (n + 1).min(99_999)))));
    assert_eq!(Folder::found(items).unwrap().1, 99_998);
    println!("{:?}", start.elapsed());
}
