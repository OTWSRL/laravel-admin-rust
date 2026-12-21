//! What this application adds to its admin: its accounts, as a list.

use laravel::prelude::Request;
use otwdesign_admin::{Action, BulkAction, Column, ListQuery, Listing, Notice, Resource, Row, Sort};

use crate::models::Account;

/// The accounts list: three to a page so the browser tests can page through a few rows.
pub struct Accounts;

impl Resource for Accounts {
    fn slug(&self) -> &str {
        "accounts"
    }

    fn label(&self) -> &str {
        "Accounts"
    }

    fn noun(&self) -> (&str, &str) {
        ("account", "accounts")
    }

    fn capability(&self, action: Action<'_>) -> &str {
        match action {
            Action::Bulk(_) => "delete_accounts",
            _ => "list_accounts",
        }
    }

    fn columns(&self) -> Vec<Column> {
        vec![
            Column::new("name", "Name").sortable(),
            Column::new("email", "Email").sortable(),
            Column::new("role", "Role"),
        ]
    }

    fn searchable(&self) -> bool {
        true
    }

    fn per_page(&self) -> u64 {
        3
    }

    fn bulk_actions(&self) -> Vec<BulkAction> {
        vec![BulkAction::new("delete", "Delete").confirm("Delete the selected accounts?")]
    }

    async fn list(&self, _: &Request, query: &ListQuery) -> laravel::Result<Listing> {
        let mut accounts = Account::query();
        if let Some(search) = &query.search {
            accounts = accounts.filter(Account::name.contains(search) | Account::email.contains(search));
        }
        accounts = match &query.sort {
            Some(Sort {
                column,
                descending: true,
            }) if column == "email" => accounts.order_by(Account::email.desc()),
            Some(Sort { column, .. }) if column == "email" => accounts.order_by(Account::email),
            Some(Sort { descending: true, .. }) => accounts.order_by(Account::name.desc()),
            Some(_) => accounts.order_by(Account::name),
            None => accounts.order_by(Account::id),
        };
        let page = accounts.paginate(query.per_page).page(query.page).await?;
        let total = page.total();
        let rows = page
            .into_items()
            .into_iter()
            .map(|account| {
                Row::new(account.id)
                    .cell("name", account.name)
                    .cell("email", account.email)
                    .cell("role", if account.staff { "Administrator" } else { "Reader" })
            })
            .collect();

        Ok(Listing { rows, total })
    }

    /// Deletes the ticked accounts: never the one doing the deleting, and never one that holds
    /// a role or a capability. Those are users of the admin, and the Users screen has rules for
    /// them that a plain list like this one doesn't.
    async fn bulk(&self, request: &Request, action: &str, ids: &[String]) -> laravel::Result<Notice> {
        // Each action is named. A resource that runs its one action whatever was asked for runs
        // it for someone who may only run another.
        if action != "delete" {
            laravel::abort!(403);
        }
        let me: Option<Account> = request.user().await?;
        let me = me.map(|account| account.id);
        let ids: Vec<i64> = ids
            .iter()
            .filter_map(|id| id.parse().ok())
            .filter(|id| Some(*id) != me)
            .collect();
        if ids.is_empty() {
            return Ok(Notice::error("You can't delete your own account."));
        }
        let (mut deleted, mut kept) = (0_usize, 0_usize);
        for account in Account::query().filter(Account::id.is_in(ids)).get().await? {
            // Spatie is asked, and not only its rows read: an application's own rule may let
            // someone into the admin who holds no role and no grant.
            let enters = otwdesign_admin::Access::for_user(&account)
                .await?
                .can(otwdesign_admin::capability::ACCESS_ADMIN)
                .await?;
            // And its rows are read in every guard: an account may hold a role in a guard the
            // admin doesn't use, which Spatie's answer for the admin's guard says nothing of.
            let holds = async |table: &'static str| {
                laravel::db::table(table)
                    .filter(
                        laravel::db::col("model_type").eq(<Account as laravel::model::Model>::META.morph)
                            & laravel::db::col("model_id").eq(account.id),
                    )
                    .exists()
                    .await
            };
            if enters || holds("model_has_roles").await? || holds("model_has_permissions").await? {
                kept += 1;
                continue;
            }
            // Deleted as a model, so that what listens for a deleted user hears of it.
            account.delete().await?;
            deleted += 1;
        }
        let kept = if kept == 0 {
            String::new()
        } else {
            format!(
                " {kept} kept: an account that may enter the admin, or holds a role, is deleted on the Users screen."
            )
        };
        if deleted == 0 {
            return Ok(Notice::error(format!("No accounts were deleted.{kept}")));
        }
        let noun = if deleted == 1 { "account" } else { "accounts" };

        Ok(Notice::success(format!("{deleted} {noun} deleted.{kept}")))
    }
}
