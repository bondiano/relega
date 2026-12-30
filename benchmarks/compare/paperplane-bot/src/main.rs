use std::env;
use std::net::SocketAddr;

use paperplane::prelude::*;
use tokio::net::TcpListener;

async fn on_message(msg: Ctx<Message>) -> HandlerResult {
    let _ = msg.answer("pong").await?;
    Ok(())
}

async fn on_callback(cb: Ctx<CallbackQuery>) -> HandlerResult {
    let _ = cb.answer().await?;
    Ok(())
}

#[tokio::main]
async fn main() -> paperplane::Result<()> {
    let token = env::var("BOT_TOKEN").unwrap_or_else(|_| String::from("123456:relega_bench_token"));
    let api_base =
        env::var("API_BASE_URL").unwrap_or_else(|_| String::from("http://127.0.0.1:8081"));
    let mode = env::var("MODE").unwrap_or_else(|_| String::from("webhook"));
    let listen: SocketAddr = env::var("WEBHOOK_LISTEN")
        .unwrap_or_else(|_| String::from("127.0.0.1:8094"))
        .parse()?;

    let bot = Bot::builder(Token::parse(token)?).api_url(api_base).build();
    let router = Router::new()
        .message(any(), on_message)
        .callback_query(any(), on_callback);
    let dispatcher = Dispatcher::new(router);

    if mode == "polling" {
        dispatcher.run_polling(bot).await?;
    } else {
        let handler = dispatcher
            .webhook(bot, format!("http://{listen}/webhook"))
            .background(true)
            .prepare()?;
        let app = axum::Router::new().nest("/webhook", handler.into_router());
        let listener = TcpListener::bind(listen).await?;
        axum::serve(listener, app).await?;
    }
    Ok(())
}
