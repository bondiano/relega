import { Bot } from "grammy";

const token = process.env.BOT_TOKEN ?? "123456:relega_bench_token";
const apiBase = (process.env.API_BASE_URL ?? "http://127.0.0.1:8081").replace(/\/$/, "");
const mode = process.env.MODE ?? "webhook";
const listen = process.env.WEBHOOK_LISTEN ?? "127.0.0.1:8095";
const [hostname, portStr] = listen.split(":");
const port = Number(portStr ?? "8095");

const bot = new Bot(token, {
  client: { apiRoot: apiBase },
  botInfo: {
    id: 123456,
    is_bot: true,
    first_name: "BenchBot",
    username: "bench_bot",
    can_join_groups: true,
    can_read_all_group_messages: false,
    supports_inline_queries: false,
    can_connect_to_business: false,
    has_main_web_app: false,
  },
});

bot.on("message:text", async (ctx) => {
  await ctx.reply("pong");
});

bot.on("callback_query:data", async (ctx) => {
  await ctx.answerCallbackQuery();
});

if (mode === "polling") {
  await bot.start({ drop_pending_updates: false });
} else {
  Bun.serve({
    hostname,
    port,
    async fetch(req) {
      const url = new URL(req.url);
      if (req.method === "POST" && url.pathname === "/webhook") {
        const update = await req.json();
        void bot.handleUpdate(update);
        return new Response("ok", { status: 200 });
      }
      return new Response("not found", { status: 404 });
    },
  });
}
