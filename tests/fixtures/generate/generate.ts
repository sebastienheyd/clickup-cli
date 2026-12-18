/**
 * Generates the reference outputs of the rich text conversion from the
 * TypeScript code of clickup-mcp, which the Rust port must reproduce.
 *
 * Run from a clickup-mcp checkout (its node_modules provide remark), with
 * absolute paths to this repository:
 *   cd path/to/clickup-mcp && npx tsx \
 *     /abs/clickup-cli/tests/fixtures/generate/generate.ts /abs/clickup-cli/tests/fixtures/richtext
 * CLICKUP_MCP_SRC overrides the location of clickup-mcp's src directory.
 *
 * Inputs:  write/<case>.md   (markdown written by a user)
 *          read/<case>.json  (comment fragments as stored by ClickUp)
 * Outputs: write/<case>.expected.json, write/<case>.roundtrip.md,
 *          read/<case>.expected.md
 */
import * as fs from "fs";
import * as path from "path";

const MCP_SRC = process.env.CLICKUP_MCP_SRC ?? path.join(process.cwd(), "src");
// eslint-disable-next-line @typescript-eslint/no-var-requires
const text = require(path.join(MCP_SRC, "clickup-text"));

async function readToMarkdown(items: unknown[]): Promise<string> {
  const blocks = await text.convertClickUpTextItemsToToolCallResult(items);
  return blocks
    .filter((b: any) => b.type === "text")
    .map((b: any) => b.text)
    .join("\n\n");
}

async function main(): Promise<void> {
  const root = process.argv[2];
  if (!root) {
    throw new Error("usage: generate.ts <fixtures/richtext dir>");
  }

  const writeDir = path.join(root, "write");
  for (const file of fs.readdirSync(writeDir).filter((f) => f.endsWith(".md") && !f.endsWith(".roundtrip.md")).sort()) {
    const name = file.slice(0, -3);
    const markdown = fs.readFileSync(path.join(writeDir, file), "utf8");
    const fragments = text.convertMarkdownToClickUpBlocks(markdown);
    fs.writeFileSync(path.join(writeDir, `${name}.expected.json`), JSON.stringify(fragments, null, 2) + "\n");
    fs.writeFileSync(path.join(writeDir, `${name}.roundtrip.md`), await readToMarkdown(fragments));
  }

  const readDir = path.join(root, "read");
  for (const file of fs.readdirSync(readDir).filter((f) => f.endsWith(".json")).sort()) {
    const name = file.slice(0, -5);
    const items = JSON.parse(fs.readFileSync(path.join(readDir, file), "utf8"));
    fs.writeFileSync(path.join(readDir, `${name}.expected.md`), await readToMarkdown(items));
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});
