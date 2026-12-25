// The framework's own tables for a queue kept in the database: what waits there, and what failed,
// stays in them. A test looks for a secret in all that is stored.
laravel::queue::tables!();
