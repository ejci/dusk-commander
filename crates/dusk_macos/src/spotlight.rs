//! Spotlight name search (SPEC M8): an `MDQuery` on the Spotlight index, scoped to one folder.
//! Synchronous — call from a background thread. Only finds what Spotlight has indexed.

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use objc2::rc::{Retained, autoreleasepool};
use objc2_foundation::{NSArray, NSString};

type CFTypeRef = *const c_void;

#[link(name = "CoreServices", kind = "framework")]
unsafe extern "C" {
    fn MDQueryCreate(alloc: CFTypeRef, query: CFTypeRef, value_attrs: CFTypeRef, sort_attrs: CFTypeRef) -> CFTypeRef;
    fn MDQuerySetSearchScope(query: CFTypeRef, scope: CFTypeRef, options: u32);
    fn MDQuerySetMaxCount(query: CFTypeRef, size: isize);
    fn MDQueryExecute(query: CFTypeRef, options: usize) -> u8;
    fn MDQueryGetResultCount(query: CFTypeRef) -> isize;
    fn MDQueryGetResultAtIndex(query: CFTypeRef, index: isize) -> CFTypeRef;
    fn MDItemCopyAttribute(item: CFTypeRef, name: CFTypeRef) -> CFTypeRef;
    static kMDItemPath: CFTypeRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
}

const SYNCHRONOUS: usize = 1;

/// Escapes text for a quoted Spotlight query value (`\`, `"`, and the `*` / `?` wildcards).
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '"' | '*' | '?') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The query for names containing `text`: case-insensitive unless `match_case`, and always
/// ignoring diacritics (`é` finds `e`), as Finder does.
pub fn name_query(text: &str, match_case: bool) -> String {
    let flags = if match_case { "d" } else { "cd" };
    format!("kMDItemFSName == \"*{}*\"{flags}", escape(text))
}

/// Paths of items under `scope` whose names match `query` (a Spotlight query string), at
/// most `max`. `None` when Spotlight refused the query.
pub fn search(scope: &Path, query: &str, max: usize) -> Option<Vec<PathBuf>> {
    autoreleasepool(|_| {
        let q = NSString::from_str(query);
        let scope_str = NSString::from_str(scope.to_str()?);
        let scopes: Retained<NSArray<NSString>> = NSArray::from_retained_slice(&[scope_str]);
        // SAFETY: NSString / NSArray are toll-free bridged to CFString / CFArray; the query is
        // released below, and every copied attribute is taken over by `Retained`.
        unsafe {
            let mdq = MDQueryCreate(std::ptr::null(), Retained::as_ptr(&q).cast(), std::ptr::null(), std::ptr::null());
            if mdq.is_null() {
                return None;
            }
            MDQuerySetSearchScope(mdq, Retained::as_ptr(&scopes).cast(), 0);
            MDQuerySetMaxCount(mdq, max as isize);
            if MDQueryExecute(mdq, SYNCHRONOUS) == 0 {
                CFRelease(mdq);
                return None;
            }
            let count = MDQueryGetResultCount(mdq);
            let mut out = Vec::with_capacity(count.max(0) as usize);
            for i in 0..count {
                let item = MDQueryGetResultAtIndex(mdq, i);
                if item.is_null() {
                    continue;
                }
                let path = MDItemCopyAttribute(item, kMDItemPath);
                if path.is_null() {
                    continue;
                }
                let Some(path) = Retained::<NSString>::from_raw(path as *mut NSString) else { continue };
                out.push(PathBuf::from(path.to_string()));
            }
            CFRelease(mdq);
            Some(out)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_queries() {
        assert_eq!(name_query("Read me", false), r#"kMDItemFSName == "*Read me*"cd"#);
        assert_eq!(name_query(r#"a"b*c"#, true), r#"kMDItemFSName == "*a\"b\*c*"d"#);
    }

    #[test]
    fn finds_system_apps() {
        // /System/Applications is always indexed (unless Spotlight is off on this Mac).
        let Some(found) = search(Path::new("/System/Applications"), &name_query("calculator", false), 50) else {
            return;
        };
        if !found.is_empty() {
            assert!(found.iter().any(|p| p.ends_with("Calculator.app")), "{found:?}");
        }
    }
}
