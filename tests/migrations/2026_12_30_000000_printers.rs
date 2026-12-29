/// Records of one package, and what other packages keep for them: for the tests of boxes and columns on
/// another package's screens.
pub async fn migrate(tx: &mut laravel::db::Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("printers", |table| {
            table.id();
            table.string("name");
        })
        .await?;
    tx.schema()
        .create("printer_words", |table| {
            table.string("kept_by");
            table.big_integer("printer_id");
            table.string("until");
            table.string("covers");
            table.primary(["kept_by", "printer_id"]);
        })
        .await
}
