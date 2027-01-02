//! Who sits where: the example of a page of a package's own that a card can't draw ([`framed`]).
//! It has a view, a stylesheet and a script of its own, an address below its own for each floor,
//! and a form. A button of its script's asks for the password where the page stands. It is kept in
//! memory, and has nothing to do with the cupboard.

use std::sync::{LazyLock, Mutex, PoisonError};

use laravel::http::{NoContent, StatusCode};
use laravel::prelude::*;
use laravel::routing::Router;
use laravel::view::{data, view};
use otwdesign_admin::{Framed, Notice, authorize, confirm, framed};
use serde::Serialize;
use serde_json::json;

use crate::models::Account;

/// The capability to see who sits where, and to give somebody a desk.
pub const SEE: &str = "see_floor_plan";

/// What the package serves its files and finds its view under.
pub const NAME: &str = "floor";

/// How many desks a floor has.
const DESKS: usize = 6;

#[derive(Clone, Default, Serialize)]
struct Desk {
    /// Whoever sits there typed it.
    who: String,
}

/// The two floors there are.
static FLOORS: LazyLock<Mutex<[Vec<Desk>; 2]>> = LazyLock::new(|| {
    let mut ground = vec![Desk::default(); DESKS];
    ground[1].who = "Bo <b onclick=\"steal()\">Berg</b>".to_owned();

    Mutex::new([ground, vec![Desk::default(); DESKS]])
});

/// The page's addresses, inside the admin.
pub fn routes(route: &mut Router) {
    route.get("/floor-plan", async |request: Request| plan(&request, 1).await);
    route.get(
        "/floor-plan/{floor}",
        async |Params(floor): Params<usize>, request: Request| plan(&request, floor).await,
    );
    route.post("/floor-plan/{floor}", seat);
    route.post("/floor-plan/{floor}/clear", clear);
}

async fn plan(request: &Request, floor: usize) -> laravel::Result<Framed> {
    authorize(request, SEE).await?;
    let desks = {
        let floors = FLOORS.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(desks) = floor.checked_sub(1).and_then(|at| floors.get(at)) else {
            laravel::abort!(404);
        };
        desks.clone()
    };
    let html = view("floor::plan", data! { floor, desks }).render()?;

    Ok(framed(format!("Floor {floor}"), html)
        .style(NAME, "plan.css")
        .script(NAME, "plan.js"))
}

/// Who may give somebody a desk is asked by the page itself.
#[laravel::input]
#[validate(authenticated)]
struct Seat {
    #[validate(required, max_length(60))]
    who: String,
    #[validate(required, min_value(1), max_value(6))]
    desk: usize,
}

async fn seat(Params(floor): Params<usize>, request: Request) -> laravel::Result<Redirect> {
    let access = authorize(&request, SEE).await?;
    let Seat { who, desk } = request.validate::<Seat>().await?;
    // Asked again right before it is done.
    if !access.now::<Account>().await?.can(SEE).await? {
        laravel::abort!(403);
    }
    {
        let mut floors = FLOORS.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(at) = floor
            .checked_sub(1)
            .and_then(|at| floors.get_mut(at))
            .and_then(|desks| desks.get_mut(desk - 1))
        else {
            laravel::abort!(404);
        };
        who.clone_into(&mut at.who);
    }
    Notice::success(format!("{who} has desk {desk}.")).on_next_page(&request)?;

    Ok(Redirect::to(request.path()))
}

/// Takes everybody off a floor, which an open session alone isn't enough for. The page's script asks for it, and where the
/// password wasn't typed lately has it typed right there: what stands in the form beside it isn't lost.
async fn clear(Params(floor): Params<usize>, request: Request) -> laravel::Result<Response> {
    let access = authorize(&request, SEE).await?;
    if !confirm::is_typed(&request) {
        let why = json!({ "message": "Type your password to clear the floor." });
        return Ok(Json(why).into_response().with_status(StatusCode::LOCKED));
    }
    // Asked again right before it is done.
    if !access.now::<Account>().await?.can(SEE).await? {
        laravel::abort!(403);
    }
    {
        let mut floors = FLOORS.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(desks) = floor.checked_sub(1).and_then(|at| floors.get_mut(at)) else {
            laravel::abort!(404);
        };
        desks.fill(Desk::default());
    }

    Ok(NoContent.into_response())
}
