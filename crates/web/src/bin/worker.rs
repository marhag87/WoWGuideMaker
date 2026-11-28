//! The page's planning worker (a Web Worker built by Trunk): see `web::planning`.

use gloo::worker::Registrable;
use web::planning::Cbor;
use web::planning::PlanWorker;

fn main() {
    PlanWorker::registrar().encoding::<Cbor>().register();
}
