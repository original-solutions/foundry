import { readFileSync, writeFileSync } from "node:fs";

const px = (value) => /^-?[\d.]+px$/.test(value ?? "") && Number.parseFloat(value);

function sides(style) {
  const [top = 0, right = top, bottom = top, left = right] = (style.match(/(?:^|; )padding: ([^;]+)/)?.[1] ?? "0px").split(" ").map((side) => Number.parseFloat(side));
  return { width: left + right, height: top + bottom };
}

function withoutPadding(style) {
  if (!style.includes("box-sizing: content-box")) return style;
  const padding = sides(style);
  return style.replace(/(^|; )(width|height): ([^;]+)/g, (whole, before, name, value) => {
    const size = px(value);
    return size === false ? whole : `${before}${name}: ${Number((size - padding[name]).toFixed(3))}px`;
  });
}

function rootHeight(html) {
  const height = html.match(/<body[\s\S]*?<div[\s\S]*?height: ([\d.]+)px/)?.[1];
  if (!height) throw new Error("the frame has no fixed height");
  return Number(height);
}

function tabBarTop(html) {
  const style = html.match(/data-pencil-name="Tab Bar"\s+style="([^"]*)"/)?.[1];
  const top = style?.match(/(?:^|; )top: ([\d.]+)px/)?.[1];
  return top && Number(top);
}

function pageLayer(html) {
  const phone = tabBarTop(html);
  const menu = html.includes('data-pencil-name="Settings Nav"') ? 260 : 0;
  const [left, top, width, bottom] = phone ? [0, 89, 390, phone] : [menu, 57, 1440 - menu, rootHeight(html)];
  return `      <div data-pencil-name="Page" style="height: ${bottom - top}px; left: ${left}px; pointer-events: none; position: absolute; top: ${top}px; width: ${width}px; z-index: 999"></div>\n`;
}

for (const file of process.argv.slice(2)) {
  const html = readFileSync(file, "utf8");
  if (html.includes('data-pencil-name="Page"')) {
    console.log(`${file}: already prepared`);
    continue;
  }
  const sized = html.replace(/style="([^"]*)"/g, (_, style) => `style="${withoutPadding(style)}"`);
  const end = sized.lastIndexOf("    </div>\n  </body>");
  if (end < 0) throw new Error(`${file}: the frame's closing tag is not where pen.dev puts it`);
  writeFileSync(file, sized.slice(0, end) + pageLayer(sized) + sized.slice(end));
}
