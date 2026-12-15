//! Project Eris' `regional.db`: the stock menu reads it. LPSX does not need it, but
//! libraries that still have it keep the database in sync with the game folders.

use crate::library::{Game, Metadata};
use rusqlite::{Connection, params};
use std::path::Path;

pub const ERIS_DB: &str = "project_eris/etc/project_eris/SYS/databases/regional.db";

pub fn path(root: &Path) -> std::path::PathBuf {
    root.join(ERIS_DB)
}

fn connect(root: &Path) -> Option<Connection> {
    let path = path(root);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return None;
    }
    Connection::open(path).ok()
}

fn row_id(connection: &Connection, game: &Game) -> Result<Option<i64>, String> {
    let folder = game.folder.as_deref().unwrap_or("");
    let Ok(id) = folder.parse::<i64>() else {
        return Ok(None);
    };
    let Some(disc) = game.discs.first() else {
        return Ok(None);
    };
    let mut statement = connection
        .prepare("SELECT GAME_ID FROM DISC WHERE GAME_ID=?1 AND DISC_NUMBER=1 AND BASENAME=?2")
        .map_err(|error| error.to_string())?;
    let found = statement
        .query_row(params![id, disc], |row| row.get::<_, i64>(0))
        .ok();
    Ok(found)
}

/// Update the row of a legacy numbered folder when its first disc still matches.
pub fn update(root: &Path, game: &Game, info: &Metadata) -> Result<(), String> {
    let Some(connection) = connect(root) else {
        return Ok(());
    };
    let Some(id) = row_id(&connection, game)? else {
        return Ok(());
    };
    connection
        .execute(
            "UPDATE MENU_ENTRIES SET GAME_TITLE_STRING=?1, PUBLISHER_NAME=?2, RELEASE_YEAR=?3, PLAYERS=?4 WHERE GAME_ID=?5",
            params![
                info.title.trim(),
                info.publisher.trim(),
                info.year.trim().parse::<i64>().unwrap_or(0),
                info.players.trim().parse::<i64>().unwrap_or(1),
                id,
            ],
        )
        .map_err(|error| error.to_string())?;
    Ok(())
}

/// Add the row for a newly added game, in the same order the web manager inserts it.
pub fn insert(root: &Path, folder: &str, info: &Metadata, discs: &[String]) -> Result<(), String> {
    let Some(connection) = connect(root) else {
        return Ok(());
    };
    let Ok(id) = folder.parse::<i64>() else {
        return Ok(());
    };
    let exists: i64 = connection
        .query_row(
            "SELECT COUNT(*) FROM MENU_ENTRIES WHERE GAME_ID=?1",
            params![id],
            |row| row.get(0),
        )
        .map_err(|error| error.to_string())?;
    if exists != 0 {
        return Ok(());
    }
    let transaction = connection
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute(
            "INSERT INTO MENU_ENTRIES (GAME_ID, GAME_TITLE_STRING, PUBLISHER_NAME, RELEASE_YEAR, PLAYERS, RATING_IMAGE, GAME_MANUAL_QR_IMAGE, LINK_GAME_ID, POSITION) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
            params![
                id,
                info.title.trim(),
                info.publisher.trim(),
                info.year.trim().parse::<i64>().unwrap_or(0),
                info.players.trim().parse::<i64>().unwrap_or(1),
                "CERO_A",
                "QR_Code_GM",
                "",
                id,
            ],
        )
        .map_err(|error| error.to_string())?;
    for (index, disc) in discs.iter().enumerate() {
        transaction
            .execute(
                "INSERT INTO DISC (GAME_ID, DISC_NUMBER, BASENAME) VALUES (?1,?2,?3)",
                params![id, index as i64 + 1, disc],
            )
            .map_err(|error| error.to_string())?;
    }
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

/// Remove the row of a deleted legacy game, when the folder and disc still identify it.
pub fn delete(root: &Path, game: &Game) -> Result<(), String> {
    let Some(connection) = connect(root) else {
        return Ok(());
    };
    let Some(id) = row_id(&connection, game)? else {
        return Ok(());
    };
    let transaction = connection
        .unchecked_transaction()
        .map_err(|error| error.to_string())?;
    transaction
        .execute("DELETE FROM DISC WHERE GAME_ID=?1", params![id])
        .map_err(|error| error.to_string())?;
    transaction
        .execute("DELETE FROM MENU_ENTRIES WHERE GAME_ID=?1", params![id])
        .map_err(|error| error.to_string())?;
    transaction.commit().map_err(|error| error.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use tempfile::TempDir;

    fn fixture() -> (TempDir, std::path::PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let path = path(tmp.path());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let connection = Connection::open(&path).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE \"MENU_ENTRIES\" (\"GAME_ID\" INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, \"GAME_TITLE_STRING\" TEXT NULL, \"PUBLISHER_NAME\" TEXT NULL, \"RELEASE_YEAR\" INTEGER NOT NULL, \"PLAYERS\" INTEGER NOT NULL, \"RATING_IMAGE\" TEXT NULL, \"GAME_MANUAL_QR_IMAGE\" TEXT NULL, \"LINK_GAME_ID\" TEXT NULL, \"POSITION\" INTEGER NULL);
                 CREATE TABLE \"DISC\" (\"DISC_ID\" INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT, \"GAME_ID\" INTEGER NOT NULL, \"DISC_NUMBER\" INTEGER NOT NULL, \"BASENAME\" TEXT NULL);",
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO MENU_ENTRIES (GAME_ID, GAME_TITLE_STRING, PUBLISHER_NAME, RELEASE_YEAR, PLAYERS) VALUES (1,'Old','Pub',1996,1)",
                params![],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO DISC (GAME_ID, DISC_NUMBER, BASENAME) VALUES (1,1,'SLUS-00001')",
                params![],
            )
            .unwrap();
        drop(connection);
        (tmp, path)
    }

    #[test]
    fn updates_and_deletes_only_matching_legacy_rows() {
        let (tmp, path) = fixture();
        let root = tmp.path();
        let game = Game {
            key: "eris:games/1".into(),
            system: "eris".into(),
            metadata: Metadata::default(),
            cover: None,
            cover_target: None,
            background: None,
            media_art: None,
            logo: None,
            dir: "games/1".into(),
            ini: "games/1/Game.ini".into(),
            has_ini: true,
            description: "games/1/description.txt".into(),
            content: Vec::new(),
            discs: vec!["SLUS-00001".into()],
            folder: Some("1".into()),
            stem: None,
            exec: None,
            serial: String::new(),
            missing_content: false,
            native: false,
            layout: crate::library::Layout::PlayStation,
        };
        update(
            root,
            &game,
            &Metadata {
                title: "New".into(),
                publisher: "Studio".into(),
                year: "2001".into(),
                players: "2".into(),
                ..Metadata::default()
            },
        )
        .unwrap();
        let connection = Connection::open(&path).unwrap();
        let row: (String, String, i64, i64) = connection
            .query_row(
                "SELECT GAME_TITLE_STRING, PUBLISHER_NAME, RELEASE_YEAR, PLAYERS FROM MENU_ENTRIES WHERE GAME_ID=1",
                params![],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, ("New".into(), "Studio".into(), 2001, 2));
        drop(connection);

        let mut wrong = game.clone();
        wrong.discs = vec!["SLUS-99999".into()];
        delete(root, &wrong).unwrap();
        let connection = Connection::open(&path).unwrap();
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM MENU_ENTRIES", params![], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
        delete(root, &game).unwrap();
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM MENU_ENTRIES", params![], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 0);
    }
}
