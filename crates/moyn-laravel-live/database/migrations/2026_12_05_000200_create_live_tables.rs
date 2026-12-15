use laravel::db::Transaction;

// A stream's events, each with its number in the stream; and the sockets that read a stream now, for who is here.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("live_streams", |table| {
            table.id();
            table.big_integer("account_id");
            table.string("name");
            table.big_integer("last_seq").default(0);
            table.timestamps();
            table.unique(["account_id", "name"]);
        })
        .await?;

    tx.schema()
        .create("live_events", |table| {
            table.id();
            table.big_integer("account_id");
            table.foreign_id("live_stream_id").constrained().cascade_on_delete();
            table.big_integer("seq");
            table.jsonb("body");
            table.timestamps();
            table.unique(["live_stream_id", "seq"]);
        })
        .await?;

    tx.schema()
        .create("live_presences", |table| {
            table.id();
            table.big_integer("account_id");
            table.foreign_id("live_stream_id").constrained().cascade_on_delete();
            table.string("socket").length(36);
            table.string("holder").length(255);
            table.timestamp("seen_at");
            table.timestamps();
            table.unique(["socket"]);
            table.index(["live_stream_id", "seen_at"]);
        })
        .await
}
