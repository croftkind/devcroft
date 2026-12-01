CREATE TABLE IF NOT EXISTS profile_directories (
    profile_id TEXT PRIMARY KEY REFERENCES profiles(profile_id) ON DELETE CASCADE,
    directory_name TEXT NOT NULL UNIQUE
        CHECK(directory_name <> '' AND directory_name NOT GLOB '*[^a-z0-9-]*')
);
