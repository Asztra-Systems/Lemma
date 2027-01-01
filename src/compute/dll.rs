//! What Windows loads together with a program.
//!
//! A program says itself which DLLs it needs, and each of these says the same. Whatever is not a part of Windows has to lie
//! beside the program, because there is no other place where Windows would look for it here.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use lemma_exec::system;

fn long(file: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(file.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize)
}

fn short(file: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(file.get(at..at.checked_add(2)?)?.try_into().ok()?) as usize)
}

/// Where the head of a PE file for 64 bits is. Nothing if this is no such file.
fn head(file: &[u8]) -> Option<usize> {
    let head = long(file, 60)?;
    let is_it = file.get(..2)? == b"MZ"
        && file.get(head..head.checked_add(4)?)? == b"PE\0\0"
        && short(file, head + 24)? == 0x20b;
    is_it.then_some(head)
}

/// How much memory this program takes before it does anything: its code, and all variables that are there from the beginning.
pub fn image(program: &Path) -> Option<u64> {
    let mut file = Vec::new();
    fs::File::open(program).ok()?.take(4_096).read_to_end(&mut file).ok()?;
    long(&file, head(&file)? + 80).map(|bytes| bytes as u64)
}

/// The names in its table of imports.
fn imports(file: &[u8]) -> Option<Vec<String>> {
    let [long, short] = [long, short].map(|read| move |at| read(file, at));
    let head = head(file)?;
    let (count, optional) = (short(head + 6)?, short(head + 20)?);
    let section = |index: usize| {
        let at = head + 24 + optional + 40 * index;
        Some([long(at + 8)?, long(at + 12)?, long(at + 16)?, long(at + 20)?])
    };
    let sections = (0..count).map(section).collect::<Option<Vec<_>>>()?;
    // Where something is in the file that is at this place in memory.
    let find = |place: usize| {
        let is_in = |[size, start, stored, _]: &&[usize; 4]| (*start..start + size.max(stored)).contains(&place);
        sections.iter().find(is_in).map(|[_, start, _, at]| place - start + at)
    };
    let table = long(head + 24 + 120)?;
    if table == 0 {
        return Some(Vec::new());
    }
    let (mut at, mut names) = (find(table)?, Vec::new());
    loop {
        let name = long(at + 12)?;
        if name == 0 {
            return Some(names);
        }
        let name = file.get(find(name)?..)?;
        let name = name.get(..name.iter().take(260).position(|byte| *byte == 0)?)?;
        names.push(String::from_utf8(name.to_vec()).ok()?);
        at += 20;
    }
}

/// Everything that has to lie beside this program, with the place where it is now. The folders are those that can have some of
/// it, and the first one that has something counts. Otherwise it returns what nobody has.
pub fn beside(program: &Path, folders: &[PathBuf]) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut known = HashMap::new();
    for entry in folders.iter().flat_map(|folder| fs::read_dir(folder).into_iter().flatten().flatten()) {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if name.ends_with(".dll") {
            known.entry(name).or_insert_with(|| entry.path());
        }
    }
    let windows = Path::new(&system()).join("System32");
    // Windows itself knows what these stand for, and there are no files with such names.
    let is_windows =
        |name: &str| name.starts_with("api-ms-win-") || name.starts_with("ext-ms-") || windows.join(name).is_file();
    let (mut left, mut found) = (vec![program.to_owned()], BTreeMap::new());
    while let Some(path) = left.pop() {
        let names = fs::read(&path).ok().and_then(|file| imports(&file));
        let names = names.ok_or_else(|| path.file_name().unwrap_or_default().to_string_lossy().into_owned())?;
        for name in names.into_iter().map(|name| name.to_ascii_lowercase()) {
            match known.get(&name) {
                Some(_) if found.contains_key(&name) => {}
                Some(path) => {
                    left.push(path.clone());
                    found.insert(name, path.clone());
                }
                None if name.bytes().all(|byte| byte != b'\\' && byte != b'/') && is_windows(&name) => {}
                None => return Err(name),
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_windows_loads_is_found_and_nothing_odd_does_any_harm() {
        let own = fs::read(std::env::current_exe().unwrap()).unwrap();
        let names = imports(&own).unwrap();
        assert!(names.iter().any(|name| name.eq_ignore_ascii_case("kernel32.dll")), "{names:?}");
        assert_eq!(beside(&std::env::current_exe().unwrap(), &[]), Ok(BTreeMap::new()));
        let (own_image, size) = (image(&std::env::current_exe().unwrap()).unwrap(), own.len() as u64);
        assert!((size / 2..4 * size).contains(&own_image), "{own_image} {size}");
        // Whatever is wrong with a file, somebody hears of it, and Lemma goes on.
        let head = own[..4_096].to_vec();
        assert_eq!(imports(&head), None);
        for at in 0..1_024 {
            for value in [0, 0x7f, 0xff] {
                let mut odd = head.clone();
                odd[at] = value;
                let _ = imports(&odd);
            }
        }
        for length in 0..512 {
            assert_eq!(imports(&own[..length]), None);
        }
    }
}
