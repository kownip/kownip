//! The Linux mount table (`/proc/self/mountinfo`) and FUSE configuration
//! (`/etc/fuse.conf`), read as text. Pure, so the parsing is tested on every
//! platform; the Linux backend (`super::linux`) reads the files.

use std::path::Path;

use super::Found;

/// The name a kownip FUSE mount is mounted from (`fsname`), and its subtype.
pub const SOURCE: &str = "kownip";

/// What the mount table `text` (the format of `/proc/self/mountinfo`) has at
/// `path`. The last entry at the folder wins: it is the one on top.
///
/// A kownip mount is a FUSE mount (`fuse`, or `fuse.kownip` when mounted
/// through `fusermount3`) from [`SOURCE`]; its owner is the `user_id` the
/// kernel records.
pub fn found(text: &str, path: &Path) -> Found {
    let mut found = Found::Nothing;
    for line in text.lines() {
        let Some(entry) = Entry::parse(line) else {
            continue;
        };
        if Path::new(&entry.mount_point) != path {
            continue;
        }
        found = if entry.is_kownip() {
            Found::Kownip {
                owner: entry.user_id().unwrap_or(0),
            }
        } else if entry.root != "/" {
            // A folder bound here, as a container's volume is: the mount
            // goes in a folder inside it.
            Found::Other(format!(
                "{} from {}, a bind mount of {}; bind the folder above it instead and mount in a folder inside that",
                entry.fstype, entry.source, entry.root
            ))
        } else {
            Found::Other(format!("{} from {}", entry.fstype, entry.source))
        };
    }
    found
}

/// One line of the mount table.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    /// The folder of the file system mounted here: `/`, or a folder in it
    /// for a bind mount.
    root: String,
    mount_point: String,
    fstype: String,
    source: String,
    super_options: String,
}

impl Entry {
    /// `id parent major:minor root mount-point options [optional...] - fstype
    /// source super-options`; `None` for a line that is not one.
    fn parse(line: &str) -> Option<Entry> {
        let mut fields = line.split(' ');
        let root = fields.nth(3)?;
        let mount_point = fields.next()?;
        // The mount options, then optional fields up to the separator.
        fields.next()?;
        for field in fields.by_ref() {
            if field == "-" {
                let fstype = fields.next()?;
                let source = fields.next()?;
                let super_options = fields.next().unwrap_or("");
                return Some(Entry {
                    root: unescape(root),
                    mount_point: unescape(mount_point),
                    fstype: unescape(fstype),
                    source: unescape(source),
                    super_options: unescape(super_options),
                });
            }
        }
        None
    }

    fn is_kownip(&self) -> bool {
        let fuse = self.fstype == "fuse" || self.fstype == format!("fuse.{SOURCE}");
        fuse && self.source == SOURCE
    }

    /// The `user_id=` super option: who mounted it.
    fn user_id(&self) -> Option<u32> {
        self.super_options
            .split(',')
            .find_map(|option| option.strip_prefix("user_id="))
            .and_then(|id| id.parse().ok())
    }
}

/// `field` with the kernel's octal escapes (`\040` for a space, `\011`,
/// `\012`, `\134`) decoded.
fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 4 <= bytes.len() {
            let digits = &bytes[i + 1..i + 4];
            if digits.iter().all(|d| (b'0'..=b'7').contains(d)) {
                let value = digits.iter().fold(0u32, |n, d| n * 8 + u32::from(d - b'0'));
                if let Ok(byte) = u8::try_from(value) {
                    out.push(byte);
                    i += 4;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether the FUSE configuration `text` (the format of `/etc/fuse.conf`)
/// lets users other than root mount with `allow_other`.
pub fn user_allow_other(text: &str) -> bool {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or("").trim())
        .any(|line| line == "user_allow_other")
}

#[cfg(test)]
mod tests {
    use super::*;

    const TABLE: &str = "\
22 1 0:21 / / rw,relatime shared:1 - overlay overlay rw,lowerdir=/l,upperdir=/u
35 22 0:31 / /media rw,relatime shared:9 - ext4 /dev/vda1 rw
41 35 0:44 / /media/kownip ro,nosuid,nodev,noatime shared:12 - fuse.kownip kownip ro,user_id=1000,group_id=1000
42 22 0:45 / /mnt/my\\040films ro,nosuid,nodev - fuse kownip ro,user_id=0,group_id=0,allow_other
43 22 0:46 / /mnt/nas rw - nfs4 nas:/films rw,vers=4.2
44 22 0:47 / /mnt/other rw - fuse.sshfs me@host:/srv rw,user_id=1000,group_id=1000
45 22 0:48 / /mnt/stacked rw - tmpfs tmpfs rw
46 45 0:49 / /mnt/stacked ro - fuse kownip ro,user_id=7,group_id=7
47 22 254:1 /docker/volumes/v/_data /srv/bound rw,relatime shared:1 - ext4 /dev/vda1 rw
48 47 0:50 / /srv/bound ro - fuse kownip ro,user_id=0,group_id=0
49 22 254:1 /docker/volumes/w/_data /srv/plain rw,relatime shared:1 - ext4 /dev/vda1 rw
";

    #[test]
    fn the_mount_table_says_what_is_at_a_folder() {
        let at = |path: &str| found(TABLE, Path::new(path));
        assert_eq!(at("/media/kownip"), Found::Kownip { owner: 1000 });
        // Mounted as root with mount(2): the type has no subtype.
        assert_eq!(at("/mnt/my films"), Found::Kownip { owner: 0 });
        assert_eq!(
            at("/mnt/nas"),
            Found::Other("nfs4 from nas:/films".to_string())
        );
        assert_eq!(
            at("/mnt/other"),
            Found::Other("fuse.sshfs from me@host:/srv".to_string())
        );
        // The entry on top wins.
        assert_eq!(at("/mnt/stacked"), Found::Kownip { owner: 7 });
        assert_eq!(at("/srv/bound"), Found::Kownip { owner: 0 });
        // A folder bound there (a container's volume) says so.
        assert_eq!(
            at("/srv/plain"),
            Found::Other(
                "ext4 from /dev/vda1, a bind mount of /docker/volumes/w/_data; bind the folder above it instead and mount in a folder inside that"
                    .to_string()
            )
        );
        // A folder below a mount, or not mounted at all.
        assert_eq!(at("/media/kownip/Films"), Found::Nothing);
        assert_eq!(at("/srv"), Found::Nothing);
        assert_eq!(found("garbage\n\n1 2 3\n", Path::new("/")), Found::Nothing);
    }

    #[test]
    fn escapes_are_decoded() {
        assert_eq!(unescape("/a\\040b\\011c\\012d\\134e"), "/a b\tc\nd\\e");
        assert_eq!(unescape("/plain"), "/plain");
        // Not an escape: left as it is.
        assert_eq!(unescape("/x\\9y\\04"), "/x\\9y\\04");
    }

    #[test]
    fn fuse_conf_allows_other_users_only_when_it_says_so() {
        assert!(user_allow_other("# comment\nuser_allow_other\n"));
        assert!(user_allow_other("  user_allow_other  # yes\n"));
        assert!(!user_allow_other("#user_allow_other\n"));
        assert!(!user_allow_other("mount_max = 1000\n"));
        assert!(!user_allow_other(""));
    }
}
