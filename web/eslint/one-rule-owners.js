export const OWNERS = { ended: "src/labels.ts", workspaceName: "src/factory.ts" };

const ENDED = ["finished", "failed"];
const WORKSPACE_NAME = /(^|\W)fac\\?\//;
const EQUALITY = new Set(["===", "!==", "==", "!="]);

const stringOf = (node) => {
  if (node.type === "Literal" && typeof node.value === "string") return node.value;
  if (node.type === "TemplateLiteral" && node.expressions.length === 0) return node.quasis[0].value.cooked;
  return undefined;
};

const compared = (source) => (node) => {
  if (node.type !== "BinaryExpression" || !EQUALITY.has(node.operator)) return undefined;
  const left = stringOf(node.left);
  const right = stringOf(node.right);
  if (left === undefined && right === undefined) return undefined;
  return { value: left ?? right, subject: source.getText(left === undefined ? node.left : node.right) };
};

const bySubject = (comparisons) => {
  const subjects = new Map();
  for (const { value, subject } of comparisons.filter(Boolean)) subjects.set(subject, [...(subjects.get(subject) ?? []), value]);
  return [...subjects.values()];
};

const chain = (node, operator) => (node.type === "LogicalExpression" && node.operator === operator ? [...chain(node.left, operator), ...chain(node.right, operator)] : [node]);

const ternaryTests = (node) => (node.type === "ConditionalExpression" ? [node.test, ...ternaryTests(node.alternate)] : []);

const holdsEnded = (values) => ENDED.every((value) => values.includes(value));

export default {
  meta: {
    type: "problem",
    docs: { description: "A rule the web decides in one place is decided only by its owner." },
    messages: {
      ended: `Whether a session has ended is decided by sessionEnded in ${OWNERS.ended}.`,
      workspaceName: `Factory workspace names are written and read by runWorkspace and gateWorkspace in ${OWNERS.workspaceName}.`,
    },
    schema: [],
  },
  create(context) {
    const file = context.filename.replaceAll("\\", "/");
    const owns = (key) => file.endsWith(`/web/${OWNERS[key]}`);
    const comparison = compared(context.sourceCode);
    const endedBySubject = (node, tests) => {
      for (const values of bySubject(tests.map(comparison))) ended(node, values);
    };
    const ended = (node, values) => {
      if (!owns("ended") && holdsEnded(values)) context.report({ node, messageId: "ended" });
    };
    const named = (node, texts) => {
      if (!owns("workspaceName") && texts.some((text) => WORKSPACE_NAME.test(text))) context.report({ node, messageId: "workspaceName" });
    };
    return {
      Literal(node) {
        if (typeof node.value === "string") named(node, [node.value]);
        if (node.regex) named(node, [node.regex.pattern]);
      },
      JSXText(node) {
        named(node, [node.value]);
      },
      TemplateLiteral(node) {
        named(node, node.quasis.map((quasi) => quasi.value.cooked ?? quasi.value.raw));
      },
      LogicalExpression(node) {
        if (node.parent.type === "LogicalExpression" && node.parent.operator === node.operator) return;
        endedBySubject(node, chain(node, node.operator));
      },
      ConditionalExpression(node) {
        if (node.parent.type === "ConditionalExpression" && node.parent.alternate === node) return;
        endedBySubject(node, ternaryTests(node));
      },
      ArrayExpression(node) {
        ended(node, node.elements.map((element) => (element ? stringOf(element) : undefined)));
      },
      SwitchStatement(node) {
        let run = [];
        for (const branch of node.cases) {
          run.push(branch.test ? stringOf(branch.test) : undefined);
          if (branch.consequent.length > 0) {
            ended(node, run);
            run = [];
          }
        }
        ended(node, run);
      },
    };
  },
};
