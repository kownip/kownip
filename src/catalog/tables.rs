//! Catalog table names that SQL text takes as identifiers. A query that
//! picks its table at run time interpolates one of these `&'static str`
//! names, never a string a caller passed in.

/// A table of titles or their parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleTable {
    Movies,
    Series,
    Seasons,
    Episodes,
}

impl TitleTable {
    /// The table name.
    pub const fn as_sql(self) -> &'static str {
        match self {
            Self::Movies => "movies",
            Self::Series => "series",
            Self::Seasons => "seasons",
            Self::Episodes => "episodes",
        }
    }

    /// The table that holds owners of kind `owner_kind` (`movie`, `series`,
    /// `season` or `episode`).
    pub fn of_owner(owner_kind: &str) -> Option<Self> {
        match owner_kind {
            super::OWNER_MOVIE => Some(Self::Movies),
            super::OWNER_SERIES => Some(Self::Series),
            super::OWNER_SEASON => Some(Self::Seasons),
            super::OWNER_EPISODE => Some(Self::Episodes),
            _ => None,
        }
    }
}

/// A table whose rows belong to a title or one of its parts through
/// `owner_kind` and `owner_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnedTable {
    Credits,
    ExternalIds,
    Images,
    WatchProgress,
}

impl OwnedTable {
    /// The table name.
    pub const fn as_sql(self) -> &'static str {
        match self {
            Self::Credits => "credits",
            Self::ExternalIds => "external_ids",
            Self::Images => "images",
            Self::WatchProgress => "watch_progress",
        }
    }
}

/// A table whose rows belong to a movie or series through `title_kind` and
/// `title_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleRowTable {
    TitleTags,
    TitleHistory,
}

impl TitleRowTable {
    /// The table name.
    pub const fn as_sql(self) -> &'static str {
        match self {
            Self::TitleTags => "title_tags",
            Self::TitleHistory => "title_history",
        }
    }
}

/// A table whose rows sit in a library through `library_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryRowTable {
    Title(TitleTable),
    VideoFiles,
}

impl LibraryRowTable {
    /// The table name.
    pub const fn as_sql(self) -> &'static str {
        match self {
            Self::Title(table) => table.as_sql(),
            Self::VideoFiles => "video_files",
        }
    }
}

impl From<TitleTable> for LibraryRowTable {
    fn from(table: TitleTable) -> Self {
        Self::Title(table)
    }
}
