use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    Zh,
    #[default]
    En,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum LanguagePreference {
    #[default]
    System,
    Zh,
    En,
}

impl Language {
    #[inline]
    pub fn t<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Language::Zh => zh,
            Language::En => en,
        }
    }
}

impl LanguagePreference {
    pub fn resolve(self, system_lang: Language) -> Language {
        match self {
            LanguagePreference::System => system_lang,
            LanguagePreference::Zh => Language::Zh,
            LanguagePreference::En => Language::En,
        }
    }

    pub fn next(self) -> Self {
        match self {
            LanguagePreference::System => LanguagePreference::Zh,
            LanguagePreference::Zh => LanguagePreference::En,
            LanguagePreference::En => LanguagePreference::System,
        }
    }
}

pub fn language_from_locale_tag(tag: &str) -> Language {
    let lower = tag.trim().to_ascii_lowercase();
    if lower.starts_with("zh") {
        Language::Zh
    } else {
        Language::En
    }
}

pub fn detect_system_language() -> Language {
    #[cfg(target_os = "macos")]
    {
        if let Some(tag) = detect_macos_preferred_language() {
            return language_from_locale_tag(&tag);
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(tag) = detect_windows_locale() {
            return language_from_locale_tag(&tag);
        }
    }

    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = std::env::var(var) {
            if !val.trim().is_empty() && !val.eq_ignore_ascii_case("C") {
                return language_from_locale_tag(&val);
            }
        }
    }

    Language::En
}

#[cfg(target_os = "macos")]
fn detect_macos_preferred_language() -> Option<String> {
    use std::ffi::{c_char, c_void, CStr};

    type CFArrayRef = *const c_void;
    type CFStringRef = *const c_void;
    type CFIndex = isize;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> CFArrayRef;
        fn CFArrayGetCount(the_array: CFArrayRef) -> CFIndex;
        fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: CFIndex) -> *const c_void;
        fn CFStringGetCString(
            the_string: CFStringRef,
            buffer: *mut c_char,
            buffer_size: CFIndex,
            encoding: u32,
        ) -> bool;
        fn CFRelease(cf: *const c_void);
    }

    unsafe {
        let langs = CFLocaleCopyPreferredLanguages();
        if langs.is_null() {
            return None;
        }
        let result = if CFArrayGetCount(langs) > 0 {
            let first = CFArrayGetValueAtIndex(langs, 0) as CFStringRef;
            if !first.is_null() {
                let mut buf = [0 as c_char; 64];
                if CFStringGetCString(
                    first,
                    buf.as_mut_ptr(),
                    buf.len() as CFIndex,
                    K_CF_STRING_ENCODING_UTF8,
                ) {
                    CStr::from_ptr(buf.as_ptr())
                        .to_str()
                        .ok()
                        .map(|s| s.to_string())
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        CFRelease(langs);
        result
    }
}

#[cfg(target_os = "windows")]
fn detect_windows_locale() -> Option<String> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultLocaleName(lp_locale_name: *mut u16, cch_locale_name: i32) -> i32;
    }

    let mut buf = [0_u16; 85];
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len > 1 {
        String::from_utf16(&buf[..(len as usize - 1)]).ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_tag_maps_chinese_and_english_fallback() {
        assert_eq!(language_from_locale_tag("zh_CN.UTF-8"), Language::Zh);
        assert_eq!(language_from_locale_tag("zh-Hans-CN"), Language::Zh);
        assert_eq!(language_from_locale_tag("zh-Hant-TW"), Language::Zh);
        assert_eq!(language_from_locale_tag("en_US.UTF-8"), Language::En);
        assert_eq!(language_from_locale_tag("ja-JP"), Language::En);
        assert_eq!(language_from_locale_tag(""), Language::En);
    }
}
