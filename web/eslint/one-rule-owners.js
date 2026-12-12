export const OWNERS = { ended: "src/labels.ts", workspaceName: "src/factory.ts", runStep: "src/factory.ts", relayState: "src/fleet.ts", upNext: "src/factory.ts" };

const ENDED = ["finished", "failed"];
const WORKSPACE_NAME = /(^|\W)fac\\?\//;
const EQUALITY = new Set(["===", "!==", "==", "!="]);
const STEPS = new Set(["claimed", "triage", "building", "pr-open"]);
const STEP_ONLY = new Set(["claimed", "pr-open"]);
const MEMBERSHIP = new Set(["includes", "has", "indexOf", "hasOwn"]);
const WRAPPERS = new Set(["ChainExpression", "TSAsExpression", "TSNonNullExpression", "TSSatisfiesExpression"]);

const unwrap = (node) => {
  if (node.type === "LogicalExpression") return unwrap(node.left);
  return WRAPPERS.has(node.type) ? unwrap(node.expression) : node;
};

const propertyName = (node) => (node.computed ? stringOf(node.property) : node.property.name);

const memberNamed = (node, name) => node.type === "MemberExpression" && propertyName(node) === name;

const isStep = (node) => {
  const subject = unwrap(node);
  return subject.type === "Identifier" ? subject.name === "step" : memberNamed(subject, "step");
};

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
      upNext: `Which ready issues are Up next, and which of them are blocked, is decided by upNext and readyBlocked in ${OWNERS.upNext}.`,
      relayState: `Whether a relay session shows unreachable is decided by relayState in ${OWNERS.relayState}.`,
      runStep: `A run's lifecycle step is read by stepStage, atBuildingStep, buildingNow and inReview in ${OWNERS.runStep}.`,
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
    const step = (node) => {
      if (!owns("runStep")) context.report({ node, messageId: "runStep" });
    };
    const listsSteps = (texts) => texts.some((text) => STEP_ONLY.has(text)) && texts.filter((text) => STEPS.has(text)).length > 1;
    const ready = (node) => {
      if (!owns("upNext")) context.report({ node, messageId: "upNext" });
    };
    const relay = (node) => {
      if (!owns("relayState")) context.report({ node, messageId: "relayState" });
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
      BinaryExpression(node) {
        if (node.operator === "in" && isStep(node.left)) return step(node);
        if (!EQUALITY.has(node.operator)) return;
        const left = stringOf(node.left);
        const right = stringOf(node.right);
        if ((STEPS.has(left) && isStep(node.right)) || (STEPS.has(right) && isStep(node.left))) step(node);
      },
      CallExpression(node) {
        const callee = node.callee;
        if (callee.type === "MemberExpression" && !callee.computed && MEMBERSHIP.has(callee.property.name) && node.arguments.some(isStep)) step(node);
      },
      MemberExpression(node) {
        const name = propertyName(node);
        if (name === "blockers_read") ready(node);
        if (name === "length" && memberNamed(unwrap(node.object), "blocked_by")) ready(node);
        if (name === "filter" && memberNamed(unwrap(node.object), "ready")) ready(node);
        if (node.computed && isStep(node.property)) step(node);
      },
      LogicalExpression(node) {
        if (node.parent.type === "LogicalExpression" && node.parent.operator === node.operator) return;
        const tests = chain(node, node.operator);
        endedBySubject(node, tests);
        const values = tests.map(comparison).flatMap((found) => (found ? [found.value] : []));
        if (values.includes("unreachable") && values.includes("offline")) relay(node);
      },
      ConditionalExpression(node) {
        if (stringOf(node.consequent) === "unreachable" || stringOf(node.alternate) === "unreachable") relay(node);
        if (node.parent.type === "ConditionalExpression" && node.parent.alternate === node) return;
        endedBySubject(node, ternaryTests(node));
      },
      Property(node) {
        const key = node.computed ? undefined : node.key.type === "Identifier" ? node.key.name : stringOf(node.key);
        if (key === "step" && STEP_ONLY.has(stringOf(node.value))) step(node);
      },
      ArrayExpression(node) {
        const texts = node.elements.map((element) => (element ? stringOf(element) : undefined));
        ended(node, texts);
        if (listsSteps(texts)) step(node);
      },
      SwitchStatement(node) {
        if (isStep(node.discriminant) && node.cases.some((branch) => branch.test && STEPS.has(stringOf(branch.test)))) step(node);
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
