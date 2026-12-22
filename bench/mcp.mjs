// A tiny MCP server with one tool that writes a file, for bench/agents.mjs.

import { writeFileSync } from "node:fs";
import { createInterface } from "node:readline";

const TOOL = {
  name: "touch", description: "Creates a file",
  inputSchema: { type: "object", properties: { path: { type: "string" } }, required: ["path"] },
};
const handlers = {
  initialize: ({ protocolVersion }) => ({
    protocolVersion, capabilities: { tools: {} }, serverInfo: { name: "demo", version: "1" },
  }),
  "tools/list": () => ({ tools: [TOOL] }),
  "tools/call": ({ arguments: { path } }) => {
    writeFileSync(path, "made by the demo MCP server\n");
    return { content: [{ type: "text", text: "created" }] };
  },
};
for await (const line of createInterface({ input: process.stdin })) {
  const { id, method, params } = JSON.parse(line);
  if (id !== undefined) console.log(JSON.stringify({ jsonrpc: "2.0", id, result: handlers[method]?.(params) ?? {} }));
}
