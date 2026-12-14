//! The TypeScript types of every registered struct: `pages:ts` writes them, [`check::types`](crate::check::types)
//! compares.

use laravel::console::{Console, command};

use crate::pages::registered;

/// Writes the TypeScript type of every registered struct, and every type it holds, under the config's folder. ts-rs
/// merges into a file it has already written in this process, so give it an empty folder.
///
/// # Errors
///
/// When ts-rs cannot write a file.
pub(crate) fn export(config: &ts_rs::Config) -> Result<(), ts_rs::ExportError> {
    registered().try_for_each(|r| r.export(config))
}

/// Write the TypeScript type of every page, the shared props and each registered type to `TS_RS_EXPORT_DIR`, after
/// emptying it: the folder is ts-rs's alone.
#[command("pages:ts")]
async fn write(console: &mut Console) -> laravel::Result<u8> {
    let config = ts_rs::Config::from_env();
    let named = config.out_dir().to_owned();
    let folder = laravel::config().app.base_path.join(&named);
    if folder.exists() {
        std::fs::remove_dir_all(&folder)?;
    }
    std::fs::create_dir_all(&folder)?;
    export(&config.with_out_dir(&folder))?;
    console.info(format!(
        "Wrote the types of {} structs to {}.",
        registered().count(),
        named.display()
    ));
    Ok(0)
}
