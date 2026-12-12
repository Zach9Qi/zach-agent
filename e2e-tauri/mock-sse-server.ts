import http from "node:http";
import type { AddressInfo } from "node:net";

export interface RecordedProviderRequest {
  method: string;
  url: string;
  apiKeyHeader: string | undefined;
  bodyText: string;
}

export interface LocalAnthropicMockServer {
  baseUrl: string;
  requests: RecordedProviderRequest[];
  close: () => Promise<void>;
}

export interface LocalAnthropicMockOptions {
  modelId: string;
  replyText: string;
}

function buildAnthropicTextSse(modelId: string, text: string): string {
  const messageStart = JSON.stringify({
    type: "message_start",
    message: {
      id: "msg_tauri_smoke",
      model: modelId,
      usage: { input_tokens: 12, output_tokens: 0 },
    },
  });
  const blockStart = JSON.stringify({
    type: "content_block_start",
    index: 0,
    content_block: { type: "text", text: "" },
  });
  const blockDelta = JSON.stringify({
    type: "content_block_delta",
    index: 0,
    delta: { type: "text_delta", text },
  });
  const blockStop = JSON.stringify({
    type: "content_block_stop",
    index: 0,
  });
  const messageDelta = JSON.stringify({
    type: "message_delta",
    delta: { stop_reason: "end_turn" },
    usage: { output_tokens: 8 },
  });
  const messageStop = JSON.stringify({ type: "message_stop" });

  return [
    `event: message_start\ndata: ${messageStart}\n\n`,
    `event: content_block_start\ndata: ${blockStart}\n\n`,
    `event: content_block_delta\ndata: ${blockDelta}\n\n`,
    `event: content_block_stop\ndata: ${blockStop}\n\n`,
    `event: message_delta\ndata: ${messageDelta}\n\n`,
    `event: message_stop\ndata: ${messageStop}\n\n`,
  ].join("");
}

function readRequestBody(req: http.IncomingMessage): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    req.on("data", (chunk: Buffer) => {
      chunks.push(chunk);
    });
    req.on("end", () => {
      resolve(Buffer.concat(chunks).toString("utf-8"));
    });
    req.on("error", reject);
  });
}

/**
 * 本地 Anthropic Messages 测试桩：监听 `127.0.0.1` 随机端口，
 * 响应 `GET /v1/models` 与 `POST /v1/messages` 流式 SSE，供真窗 E2E 闭环校验真实后端 HTTP 链路。
 */
export async function startLocalAnthropicMockServer(
  options: LocalAnthropicMockOptions,
): Promise<LocalAnthropicMockServer> {
  const requests: RecordedProviderRequest[] = [];

  const server = http.createServer((req, res) => {
    void (async () => {
      const method = req.method ?? "GET";
      const url = req.url ?? "/";
      const bodyText = await readRequestBody(req);
      const rawKey = req.headers["x-api-key"];
      const apiKeyHeader = Array.isArray(rawKey) ? rawKey[0] : rawKey;
      requests.push({ method, url, apiKeyHeader, bodyText });

      if (method === "GET" && url.startsWith("/v1/models")) {
        const payload = JSON.stringify({
          data: [{ id: options.modelId }],
          has_more: false,
        });
        res.writeHead(200, { "Content-Type": "application/json" });
        res.end(payload);
        return;
      }

      if (method === "POST" && url.startsWith("/v1/messages")) {
        const sse = buildAnthropicTextSse(options.modelId, options.replyText);
        res.writeHead(200, {
          "Content-Type": "text/event-stream; charset=utf-8",
          "Cache-Control": "no-cache",
          Connection: "keep-alive",
        });
        res.end(sse);
        return;
      }

      res.writeHead(404, { "Content-Type": "application/json" });
      res.end(JSON.stringify({ error: { message: `unexpected route: ${method} ${url}` } }));
    })().catch(() => {
      if (!res.headersSent) {
        res.writeHead(500);
      }
      res.end();
    });
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      server.off("error", reject);
      resolve();
    });
  });

  const addr = server.address();
  if (!addr || typeof addr === "string") {
    throw new Error("无法解析本地 Mock SSE 服务监听端口");
  }
  const port = (addr as AddressInfo).port;

  return {
    baseUrl: `http://127.0.0.1:${port}`,
    requests,
    close: async () => {
      await new Promise<void>((resolve) => {
        server.close(() => resolve());
      });
    },
  };
}
