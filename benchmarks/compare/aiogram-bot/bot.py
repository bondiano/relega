import asyncio
import os
from aiohttp import web
from aiogram import Bot, Dispatcher, types
from aiogram.client.session.aiohttp import AiohttpSession
from aiogram.client.telegram import TelegramAPIServer

token = os.environ.get("BOT_TOKEN", "123456:relega_bench_token")
api_base = os.environ.get("API_BASE_URL", "http://127.0.0.1:8081").rstrip("/")
mode = os.environ.get("MODE", "webhook")
listen = os.environ.get("WEBHOOK_LISTEN", "127.0.0.1:8096")
host, port_str = listen.split(":")
port = int(port_str)

server = TelegramAPIServer.from_base(api_base, is_local=True)
session = AiohttpSession(api=server)
bot = Bot(token=token, session=session)
dp = Dispatcher()


@dp.message()
async def on_message(message: types.Message) -> None:
    await message.answer("pong")


@dp.callback_query()
async def on_callback(callback: types.CallbackQuery) -> None:
    await callback.answer()


async def main() -> None:
    if mode == "polling":
        await dp.start_polling(bot, handle_signals=False)
    else:
        app = web.Application()

        async def handle_webhook(request: web.Request) -> web.Response:
            data = await request.json()
            update = types.Update.model_validate(data, context={"bot": bot})
            asyncio.create_task(dp.feed_update(bot, update))
            return web.Response(text="ok")

        app.router.add_post("/webhook", handle_webhook)
        runner = web.AppRunner(app)
        await runner.setup()
        site = web.TCPSite(runner, host, port)
        await site.start()
        try:
            await asyncio.Event().wait()
        finally:
            await runner.cleanup()
            await bot.session.close()


if __name__ == "__main__":
    asyncio.run(main())
