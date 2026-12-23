//! Maps file names to a coarse "kind" for icons and subtitles.

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Folder,
    Image,
    Video,
    Audio,
    Archive,
    Document,
    Code,
    DiskImage,
    Program,
    Other,
}

impl Kind {
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Folder => "folder-symbolic",
            Kind::Image => "image-x-generic-symbolic",
            Kind::Video => "video-x-generic-symbolic",
            Kind::Audio => "audio-x-generic-symbolic",
            Kind::Archive => "package-x-generic-symbolic",
            Kind::Document => "x-office-document-symbolic",
            Kind::Code => "text-x-script-symbolic",
            Kind::DiskImage => "drive-harddisk-symbolic",
            Kind::Program => "application-x-executable-symbolic",
            Kind::Other => "text-x-generic-symbolic",
        }
    }
}

fn is_one_of(ext: &str, list: &[&str]) -> bool {
    list.iter().any(|e| e.eq_ignore_ascii_case(ext))
}

pub fn kind_of(name: &str, is_dir: bool) -> Kind {
    if is_dir {
        return Kind::Folder;
    }
    let Some((_, ext)) = name.rsplit_once('.') else {
        return Kind::Other;
    };
    if is_one_of(ext, &["png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "tif", "tiff", "heic", "avif", "raw", "cr2", "nef"]) {
        Kind::Image
    } else if is_one_of(ext, &["mp4", "mkv", "webm", "mov", "avi", "flv", "wmv", "m4v", "ts"]) {
        Kind::Video
    } else if is_one_of(ext, &["mp3", "flac", "ogg", "opus", "wav", "m4a", "aac", "wma"]) {
        Kind::Audio
    } else if is_one_of(ext, &["zip", "tar", "gz", "xz", "bz2", "zst", "7z", "rar", "rpm", "deb", "jar", "tgz", "flatpak"]) {
        Kind::Archive
    } else if is_one_of(ext, &["pdf", "doc", "docx", "odt", "ods", "odp", "xls", "xlsx", "ppt", "pptx", "txt", "md", "epub", "csv", "tex"]) {
        Kind::Document
    } else if is_one_of(ext, &["rs", "c", "h", "cpp", "hpp", "py", "js", "java", "go", "sh", "rb", "php", "css", "html", "json", "toml", "yaml", "yml", "v", "sv", "vhd", "vhdl", "asc", "sp", "cir"]) {
        Kind::Code
    } else if is_one_of(ext, &["iso", "img", "qcow2", "vdi", "vmdk", "vhdx", "raw"]) {
        Kind::DiskImage
    } else if is_one_of(ext, &["so", "appimage", "exe", "dll", "bin", "o", "a"]) {
        Kind::Program
    } else {
        Kind::Other
    }
}
