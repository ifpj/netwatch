use crate::model::AppConfig;
use crate::monitor::Command;
use axum::{
    extract::{Query, State},
    http::{header, HeaderMap, StatusCode, Uri},
    response::sse::{Event, Sse},
    response::IntoResponse,
    routing::get,
    Json, Router,
};
use futures::{stream, Stream, StreamExt};
use rust_embed::RustEmbed;
use std::convert::Infallible;
use tokio::sync::{broadcast, mpsc, oneshot, watch};

#[derive(RustEmbed)]
#[folder = "static"]
struct Assets;

#[derive(Clone)]
pub struct AppState {
    pub commands: mpsc::Sender<Command>,
    pub stop: watch::Receiver<bool>,
}

pub fn app(state: AppState) -> Router {
    Router::new()
        .route("/api/events", get(sse_handler))
        .route("/api/config", get(get_config).post(update_config))
        .route("/", get(index_handler))
        .route("/index.html", get(index_handler))
        .route("/*file", get(static_handler))
        .with_state(state)
}

async fn index_handler() -> impl IntoResponse {
    static_handler(Uri::from_static("/index.html")).await
}

async fn static_handler(uri: Uri) -> impl IntoResponse {
    let mut path = uri.path().trim_start_matches('/').to_string();
    if path.starts_with("static/") {
        path = path.replace("static/", "");
    }
    if path.is_empty() {
        path = "index.html".to_string();
    }

    match Assets::get(path.as_str()) {
        Some(content) => {
            let mime = mime_guess::from_path(path).first_or_octet_stream();
            ([(header::CONTENT_TYPE, mime.as_ref())], content.data).into_response()
        }
        None => (StatusCode::NOT_FOUND, "404 Not Found").into_response(),
    }
}

#[derive(serde::Deserialize)]
struct Range {
    seconds: Option<u64>,
}

async fn sse_handler(
    State(mut state): State<AppState>,
    Query(range): Query<Range>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let stream = stream::unfold(
        (state.commands, None::<broadcast::Receiver<Option<String>>>),
        move |(tx, mut rx)| async move {
            if let Some(receiver) = &mut rx {
                match receiver.recv().await {
                    Ok(Some(json)) => {
                        return Some((Ok(Event::default().event("update").data(json)), (tx, rx)))
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                    Ok(None) | Err(broadcast::error::RecvError::Lagged(_)) => {}
                }
            }
            let (reply, result) = oneshot::channel();
            tx.send(Command::Subscribe {
                seconds: range.seconds,
                reply,
            })
            .await
            .ok()?;
            let (snapshot, receiver) = result.await.ok()?;
            let event = Event::default().event("init").json_data(snapshot).ok()?;
            Some((Ok(event), (tx, Some(receiver))))
        },
    )
    .take_until(async move {
        let _ = state.stop.wait_for(|stopped| *stopped).await;
    });
    Sse::new(stream).keep_alive(axum::response::sse::KeepAlive::default())
}

async fn get_config(State(state): State<AppState>) -> Result<impl IntoResponse, StatusCode> {
    let (reply, result) = oneshot::channel();
    state
        .commands
        .send(Command::Get(reply))
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    let (revision, config) = result.await.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok((
        [
            (header::ETAG, revision),
            (header::CACHE_CONTROL, "no-store".to_owned()),
        ],
        Json(config),
    ))
}

async fn update_config(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(config): Json<AppConfig>,
) -> Result<impl IntoResponse, StatusCode> {
    let (reply, result) = oneshot::channel();
    let expected = headers
        .get(header::IF_MATCH)
        .and_then(|h| h.to_str().ok())
        .map(str::to_owned);
    state
        .commands
        .send(Command::Save {
            config,
            expected,
            reply,
        })
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(
        match result.await.map_err(|_| StatusCode::SERVICE_UNAVAILABLE)? {
            Ok(()) => (StatusCode::OK, Json(serde_json::json!({"success":true}))),
            Err(e) => (
                StatusCode::CONFLICT,
                Json(serde_json::json!({"success":false, "error":e.to_string()})),
            ),
        },
    )
}
