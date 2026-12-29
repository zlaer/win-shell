use anyhow::Result;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PWSTR};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
};
use windows::Win32::System::Com::{
    CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, IShellItemImageFactory,
    SHGetKnownFolderItem, KF_FLAG_DEFAULT, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum AppKind {
    Win32,
    Uwp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub aumid: String,
    pub target: Option<String>,
    pub kind: AppKind,
    pub icon_key: Option<String>,
}

/// Сканирует все установленные программы Windows (классические Win32 + UWP/MSIX)
/// через официальный Shell API `FOLDERID_AppsFolder`.
/// Для полноэкранной сетки храним отдельный кэш крупных значков.
pub fn index_windows_apps(
    icons_dir: &Path,
    hide_uninstallers: bool,
    large_icons: bool,
) -> Result<Vec<AppEntry>> {
    std::fs::create_dir_all(icons_dir)?;

    let mut entries = Vec::new();
    let mut seen_keys = HashSet::new();

    unsafe {
        let com_hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let should_uninit = com_hr.is_ok();

        let folder_res: windows::core::Result<IShellItem> =
            SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None);
        if let Ok(folder) = folder_res {
            if let Ok(enum_items) =
                folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems)
            {
                let mut buffer: [Option<IShellItem>; 1] = [None];
                let mut fetched = 0u32;
                while enum_items.Next(&mut buffer, Some(&mut fetched)).is_ok() && fetched > 0 {
                    let Some(item) = buffer[0].take() else {
                        continue;
                    };

                    let name = get_display_name(&item, SIGDN_NORMALDISPLAY).unwrap_or_default();
                    let parsing = get_display_name(&item, SIGDN_PARENTRELATIVEPARSING)
                        .or_else(|| get_display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING))
                        .unwrap_or_default();
                    let abs_path = get_display_name(&item, SIGDN_DESKTOPABSOLUTEPARSING);

                    if name.trim().is_empty() || parsing.trim().is_empty() {
                        continue;
                    }
                    if should_skip_entry(&name, &parsing, hide_uninstallers) {
                        continue;
                    }

                    let dedup_key = normalize_dedup_key(&name, &parsing);
                    if !seen_keys.insert(dedup_key) {
                        continue;
                    }

                    let kind = classify_kind(&parsing);
                    let id = hash_id(&parsing);
                    let icon_key = if large_icons {
                        cache_icon_for_item(&item, &id, icons_dir, 256).ok().flatten()
                    } else {
                        None
                    }
                    .or_else(|| cache_icon_for_item(&item, &id, icons_dir, 64).ok().flatten());

                    let target = abs_path
                        .filter(|p| Path::new(p).exists())
                        .or_else(|| {
                            if Path::new(&parsing).exists() {
                                Some(parsing.clone())
                            } else {
                                None
                            }
                        });

                    entries.push(AppEntry {
                        id,
                        name,
                        aumid: parsing,
                        target,
                        kind,
                        icon_key,
                    });
                }
            }
        }

        if should_uninit {
            CoUninitialize();
        }
    }

    entries.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(entries)
}

unsafe fn get_display_name(
    item: &IShellItem,
    sigdn: windows::Win32::UI::Shell::SIGDN,
) -> Option<String> {
    let pwstr: PWSTR = item.GetDisplayName(sigdn).ok()?;
    if pwstr.0.is_null() {
        return None;
    }
    let s = pwstr.to_string().ok();
    CoTaskMemFree(Some(pwstr.0 as *const _));
    s
}

pub fn hash_id(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.to_lowercase().as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..8])
}

pub fn classify_kind(parsing_name: &str) -> AppKind {
    // UWP/MSIX AUMID обычно имеют формат "PackageFamilyName!AppId" и не содержат `\` в начале
    if parsing_name.contains('!') && !parsing_name.contains('\\') {
        AppKind::Uwp
    } else {
        AppKind::Win32
    }
}

pub fn should_skip_entry(name: &str, parsing_name: &str, hide_uninstallers: bool) -> bool {
    let n = name.trim().to_lowercase();
    let p = parsing_name.trim().to_lowercase();

    if p.starts_with("http://") || p.starts_with("https://") {
        return true;
    }
    if hide_uninstallers {
        let noisy_words = [
            "uninstall",
            "удалить ",
            "деинсталл",
            "readme",
            "справка ",
            "documentation",
            "website",
            "release notes",
        ];
        if noisy_words.iter().any(|w| n.starts_with(w) || n.contains("uninstall ")) {
            return true;
        }
    }
    false
}

pub fn normalize_dedup_key(name: &str, parsing_name: &str) -> String {
    format!(
        "{}|{}",
        name.trim().to_lowercase(),
        parsing_name.trim().to_lowercase()
    )
}

unsafe fn cache_icon_for_item(
    item: &IShellItem,
    id: &str,
    icons_dir: &Path,
    edge: i32,
) -> Result<Option<String>> {
    let filename = if edge == 64 {
        format!("{id}.png")
    } else {
        format!("{id}-{edge}.png")
    };
    let full_path = icons_dir.join(&filename);
    if full_path.exists() {
        return Ok(Some(filename));
    }

    let factory: IShellItemImageFactory = match item.cast() {
        Ok(f) => f,
        Err(_) => return Ok(None),
    };

    let size = SIZE { cx: edge, cy: edge };
    let hbitmap: HBITMAP = match factory.GetImage(size, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK) {
        Ok(bmp) => bmp,
        Err(_) => match factory.GetImage(size, SIIGBF_BIGGERSIZEOK) {
            Ok(bmp) => bmp,
            Err(_) => return Ok(None),
        },
    };

    let save_res = save_hbitmap_to_png(hbitmap, &full_path);
    let _ = DeleteObject(HGDIOBJ(hbitmap.0));

    match save_res {
        Ok(()) => Ok(Some(filename)),
        Err(err) => {
            log::debug!("Не удалось сохранить иконку для {id}: {err}");
            Ok(None)
        }
    }
}

unsafe fn save_hbitmap_to_png(hbitmap: HBITMAP, out_path: &Path) -> Result<()> {
    let mut bmp = BITMAP::default();
    let got = GetObjectW(
        HGDIOBJ(hbitmap.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bmp as *mut _ as *mut _),
    );
    if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        anyhow::bail!("Пустой BITMAP");
    }

    let width = bmp.bmWidth as u32;
    let height = bmp.bmHeight as u32;

    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: bmp.bmWidth,
            biHeight: -(bmp.bmHeight), // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut bgra = vec![0u8; (width * height * 4) as usize];
    let hdc = CreateCompatibleDC(None);
    let lines = GetDIBits(
        hdc,
        hbitmap,
        0,
        height,
        Some(bgra.as_mut_ptr() as *mut _),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(hdc);

    if lines == 0 {
        anyhow::bail!("GetDIBits вернул 0");
    }

    // BGRA -> RGBA, и проверка: если все альфа нули (редкий случай у старых иконок), ставим 255
    let any_alpha = bgra.chunks_exact(4).any(|px| px[3] != 0);
    let mut rgba = Vec::with_capacity(bgra.len());
    for px in bgra.chunks_exact(4) {
        let a = if any_alpha {
            px[3]
        } else if px[0] == 0 && px[1] == 0 && px[2] == 0 {
            0
        } else {
            255
        };
        rgba.push(px[2]);
        rgba.push(px[1]);
        rgba.push(px[0]);
        rgba.push(a);
    }

    write_rgba_png(out_path, width, height, &rgba)
}

fn write_rgba_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let file = std::fs::File::create(path)?;
    let w = std::io::BufWriter::new(file);
    let mut encoder = png::Encoder::new(w, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(rgba)?;
    Ok(())
}

pub fn icon_path(icons_dir: &Path, icon_key: &str) -> PathBuf {
    let safe_name = Path::new(icon_key)
        .file_name()
        .unwrap_or_default();
    icons_dir.join(safe_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Требуется интерактивный сеанс Windows со списком установленных приложений"]
    fn launchpad_icon_cache_is_separate() {
        let dir = tempfile::tempdir().unwrap();
        let apps = index_windows_apps(dir.path(), true, true).unwrap();
        let mut sizes = std::collections::BTreeMap::new();
        for key in apps.iter().filter_map(|app| app.icon_key.as_ref()) {
            let file = std::fs::File::open(dir.path().join(key)).unwrap();
            let reader = png::Decoder::new(file).read_info().unwrap();
            let width = reader.info().width;
            *sizes.entry(width).or_insert(0usize) += 1;
            if width > 64 {
                assert!(key.ends_with("-256.png"));
            }
        }
        println!("Размеры значков и количество: {sizes:?}");
        assert!(!sizes.is_empty());
    }

    #[test]
    fn classify_app_kinds() {
        assert_eq!(
            classify_kind("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"),
            AppKind::Uwp
        );
        assert_eq!(
            classify_kind("C:\\Program Files\\Git\\git-bash.exe"),
            AppKind::Win32
        );
        assert_eq!(classify_kind("{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\\notepad.exe"), AppKind::Win32);
    }

    #[test]
    fn filter_noise_entries() {
        assert!(should_skip_entry("Uninstall Foo", "foo.exe", true));
        assert!(should_skip_entry("Удалить программу", "foo.exe", true));
        assert!(!should_skip_entry("Uninstall Foo", "foo.exe", false));
        assert!(!should_skip_entry("Google Chrome", "Chrome", true));
    }

    #[test]
    fn hash_id_is_stable() {
        assert_eq!(hash_id("App.One"), hash_id("app.one"));
        assert_eq!(hash_id("App.One").len(), 16);
    }
}
