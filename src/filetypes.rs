//! What kind of file an extension means: its colour and its name for people.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Archive,
    Pdf,
    Doc,
    Sheet,
    Slides,
    Code,
    Exe,
    Text,
    Other,
}

pub fn kind_of(ext: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    match ext {
        "png" | "jpg" | "jpeg" | "gif" | "bmp" | "webp" | "svg" | "ico" | "tif" | "tiff" | "heic" | "avif" | "raw" | "psd" | "kra" | "xcf" => Kind::Image,
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "wmv" | "flv" | "m4v" | "mpg" | "mpeg" => Kind::Video,
        "mp3" | "flac" | "wav" | "ogg" | "m4a" | "aac" | "opus" | "wma" => Kind::Audio,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "bz2" | "zst" | "cab" | "iso" => Kind::Archive,
        "pdf" => Kind::Pdf,
        "doc" | "docx" | "odt" | "rtf" => Kind::Doc,
        "xls" | "xlsx" | "ods" | "csv" => Kind::Sheet,
        "ppt" | "pptx" | "odp" => Kind::Slides,
        "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "hpp" | "cs" | "java" | "go" | "json" | "toml" | "yaml" | "yml" | "html" | "css" | "xml" | "sh"
        | "lua" | "kt" | "swift" | "php" | "rb" | "sql" | "slint" => Kind::Code,
        "exe" | "msi" | "bat" | "cmd" | "ps1" | "com" | "appimage" | "lnk" | "dll" | "sys" => Kind::Exe,
        "txt" | "md" | "log" | "ini" | "cfg" | "conf" | "nfo" => Kind::Text,
        _ => Kind::Other,
    }
}

/// Red, green, blue.
pub fn kind_color(k: Kind) -> [u8; 3] {
    match k {
        Kind::Folder => [0x3d, 0xae, 0xe9],
        Kind::Image => [0x9b, 0x59, 0xb6],
        Kind::Video => [0xda, 0x44, 0x53],
        Kind::Audio => [0xf6, 0x74, 0x00],
        Kind::Archive => [0xc9, 0x9a, 0x2e],
        Kind::Pdf => [0xe7, 0x4c, 0x3c],
        Kind::Doc => [0x1d, 0x99, 0xf3],
        Kind::Sheet => [0x27, 0xae, 0x60],
        Kind::Slides => [0xf4, 0x77, 0x50],
        Kind::Code => [0x1a, 0xbc, 0x9c],
        Kind::Exe => [0x4d, 0x4d, 0x4d],
        Kind::Text => [0x7f, 0x8c, 0x8d],
        Kind::Other => [0x95, 0xa5, 0xa6],
    }
}

pub fn type_name(ext: &str, is_dir: bool) -> String {
    use crate::i18n::{tr, trf};
    let up = ext.to_uppercase();
    match kind_of(ext, is_dir) {
        Kind::Folder => tr("Folder").into(),
        Kind::Image => trf("{} image", &[&up]),
        Kind::Video => trf("{} video", &[&up]),
        Kind::Audio => trf("{} audio", &[&up]),
        Kind::Archive => trf("{} archive", &[&up]),
        Kind::Pdf => tr("PDF document").into(),
        Kind::Doc => trf("{} document", &[&up]),
        Kind::Sheet => trf("{} spreadsheet", &[&up]),
        Kind::Slides => trf("{} presentation", &[&up]),
        Kind::Code => trf("{} source", &[&up]),
        Kind::Exe => match ext {
            "exe" | "msi" | "appimage" => tr("Application").into(),
            "lnk" => tr("Shortcut").into(),
            "dll" | "sys" => tr("System file").into(),
            _ => tr("Script").into(),
        },
        Kind::Text => trf("{} text", &[&up]),
        Kind::Other if ext.is_empty() => tr("File").into(),
        Kind::Other => trf("{} file", &[&up]),
    }
}
