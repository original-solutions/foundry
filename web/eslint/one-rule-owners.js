export const OWNERS = { ended: "src/labels.ts", workspaceName: "src/factory.ts", runStep: "src/factory.ts", relayState: "src/fleet.ts", upNext: "src/factory.ts", offline: "src/fleet.ts", ranked: "src/fleet.ts", releases: "src/fleet.ts", checksPending: "src/shippingRead.ts", quietGlyph: "src/labels.ts", attentionCall: "src/attention/attention.ts", copyCommand: "src/useCopyCommand.ts", listeners: "src/listeners.ts", timeLimit: "src/api.ts", workspaceIn: "src/fleet.ts", sendsNow: "src/shortcut.ts", icon: "src/icons.tsx", offlineName: "src/fleet.ts", repeatOptions: "src/ScheduleFields.tsx", lineCounts: "src/LineCounts.tsx", unsaved: "src/ReviewBar.tsx", reorderGrip: "src/ReorderGrip.tsx", pageKey: "src/shortcut.ts" };

export const FAKE_DAEMON = "src/test-utils.tsx";

const ATTENTION_ROUTE = /\/api\/attention(?![\w-])/;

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

const FUNCTIONS = new Set(["ArrowFunctionExpression", "FunctionExpression", "FunctionDeclaration"]);

const holds = (node, wanted, keys, root = node) => {
  if (!node || typeof node.type !== "string") return false;
  if (node !== root && FUNCTIONS.has(node.type)) return false;
  if (wanted(node)) return true;
  return (keys[node.type] ?? []).some((key) => [node[key]].flat().some((child) => holds(child, wanted, keys, root)));
};

const namedStatus = (node) => {
  const subject = unwrap(node);
  return subject.type === "Identifier" ? subject.name === "status" : memberNamed(subject, "status");
};

const isOfflineTest = (node) =>
  node.type === "BinaryExpression" && EQUALITY.has(node.operator) && ((stringOf(node.left) === "offline" && namedStatus(node.right)) || (stringOf(node.right) === "offline" && namedStatus(node.left)));

const QUIET = ["done", "away"];

const holdsQuiet = (values) => QUIET.every((value) => values.includes(value));

const comparesMember = (node, value, name) => {
  const test = unwrap(node);
  if (test.type !== "BinaryExpression" || !EQUALITY.has(test.operator)) return false;
  return (stringOf(test.left) === value && memberNamed(unwrap(test.right), name)) || (stringOf(test.right) === value && memberNamed(unwrap(test.left), name));
};

const isListener = (type) => type.type === "TSFunctionType" && type.params.length === 0;

const isNamed = (node, name) => (node.type === "Identifier" ? node.name === name : memberNamed(node, name));

const abortsLater = (node, keys) => isNamed(node.callee, "setTimeout") && node.arguments.length > 0 && holds(node.arguments[0], (n) => memberNamed(n, "abort"), keys);

const calledWith = (node, method) => node.callee.type === "MemberExpression" && propertyName(node.callee) === method && node.arguments.length > 0;

const comparesId = (node) => {
  const test = unwrap(node);
  return test.type === "BinaryExpression" && EQUALITY.has(test.operator) && [test.left, test.right].some((side) => memberNamed(unwrap(side), "id") && unwrap(side).object.type === "Identifier");
};

const asksId = (node, method, keys) => calledWith(node, method) && holds(node.arguments[0], comparesId, keys);

const ofAnyMachine = (node) => node.type === "CallExpression" && calledWith(node, "flatMap") && node.arguments[0].body !== undefined && memberNamed(unwrap(node.arguments[0].body), "workspaces");

const ownsWorkspace = (node, keys) => {
  if (node.type !== "CallExpression" || !asksId(node, "some", keys)) return false;
  const list = unwrap(node.callee.object);
  return memberNamed(list, "workspaces") && list.object.type === "Identifier";
};

const FINDERS = ["find", "some", "filter"];

const findsWorkspace = (node, keys) =>
  (FINDERS.some((method) => asksId(node, method, keys)) && ofAnyMachine(unwrap(node.callee.object))) || (calledWith(node, "find") && holds(node.arguments[0], (n) => ownsWorkspace(n, keys), keys));

const sendChord = (tests, keys) => tests.some((test) => comparesMember(test, "Enter", "key")) && tests.some((test) => ["metaKey", "ctrlKey"].every((name) => holds(test, (n) => memberNamed(n, name), keys)));

const CLOSE_PATH = /^\s*M4 4\s*l8 8\s*M12 4\s*l-8 8\s*$/;

const drawnAt = (node, name) => {
  const found = node.attributes.find((a) => a.type === "JSXAttribute" && a.name.name === name)?.value;
  if (!found) return undefined;
  const value = found.type === "JSXExpressionContainer" ? found.expression : found;
  return value.type === "Literal" ? String(value.value) : stringOf(value);
};

const SUN_RAYS = /^\s*M8 1\.5\s*v1\.5/;
const MOON = /^\s*M13\.5 9\.6\s*A5\.75 5\.75/;

const OFFLINE_NAME = /\(offline\)/;

const isLastDot = (node) => node.name.name === "circle" && drawnAt(node, "cx") === "12.5" && drawnAt(node, "cy") === "8";

const colorsRemoved = (node) => memberNamed(unwrap(node.test), "removed") && /\btext-red-/.test(stringOf(node.consequent) ?? "");

const asksMoved = (node) => node.type === "CallExpression" && memberNamed(node.callee, "has") && isNamed(unwrap(node.callee.object), "moved");

const picksStale = (node, keys) => (calledWith(node, "filter") || calledWith(node, "flatMap")) && holds(node.arguments[0], asksMoved, keys);

const hearsKeys = (node) => node.type === "CallExpression" && isNamed(node.callee, "addEventListener") && stringOf(node.arguments[0]) === "keydown";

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
      offline: `How many machines are offline is counted by offlineCount in ${OWNERS.offline}.`,
      ranked: `The machines in coordinator order are listed by rankedMachines in ${OWNERS.ranked}.`,
      releases: `Which listed machines have a release waiting is listed by waitingReleases in ${OWNERS.releases}.`,
      checksPending: `Whether an open pull request's checks are pending is decided by checksPending in ${OWNERS.checksPending}.`,
      quietGlyph: `Whether a session row shows quiet is decided by quietGlyph in ${OWNERS.quietGlyph}.`,
      attentionCall: `The daemon's attention routes are called only from ${OWNERS.attentionCall}: read the list with allAttention.`,
      copyCommand: `A command is copied, or selected when the clipboard is refused, by useCopyCommand in ${OWNERS.copyCommand}.`,
      listeners: `Who listens to a store, and telling them, is kept by createListeners in ${OWNERS.listeners}.`,
      workspaceIn: `A workspace and its machine are found by id with workspaceIn in ${OWNERS.workspaceIn}.`,
      sendsNow: `Whether a key press sends what is typed is decided by sendsNow in ${OWNERS.sendsNow}.`,
      icon: `The close, more, sun and moon icons are drawn by CloseIcon, MoreIcon and ThemeIcon in ${OWNERS.icon}.`,
      offlineName: `A machine's name with (offline) after it is written by offlineNamed in ${OWNERS.offlineName}.`,
      repeatOptions: `How often a schedule repeats is offered by RepeatOptions in ${OWNERS.repeatOptions}.`,
      lineCounts: `The lines a change adds and removes are drawn by LineCounts in ${OWNERS.lineCounts}.`,
      unsaved: `Which unsaved changes are stale, and when leaving the page asks first, is decided by useUnsaved in ${OWNERS.unsaved}.`,
      reorderGrip: `The handle that reorders a list by a drag or the arrow keys is ReorderGrip in ${OWNERS.reorderGrip}.`,
      pageKey: `A key that works anywhere on the page is heard by useShortcut or usePageKey in ${OWNERS.pageKey}.`,
      timeLimit: `A timer that gives up on a request is kept by within in ${OWNERS.timeLimit}.`,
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
    const attention = (node, texts) => {
      if (!owns("attentionCall") && !file.endsWith(`/web/${FAKE_DAEMON}`) && texts.some((text) => ATTENTION_ROUTE.test(text))) context.report({ node, messageId: "attentionCall" });
    };
    const offlineName = (node, texts) => {
      if (!owns("offlineName") && texts.some((text) => OFFLINE_NAME.test(text))) context.report({ node, messageId: "offlineName" });
    };
    const named = (node, texts) => {
      if (!owns("workspaceName") && texts.some((text) => WORKSPACE_NAME.test(text))) context.report({ node, messageId: "workspaceName" });
    };
    return {
      Literal(node) {
        if (typeof node.value === "string") {
          named(node, [node.value]);
          offlineName(node, [node.value]);
          attention(node, [node.value]);
        }
        if (node.regex) named(node, [node.regex.pattern]);
      },
      JSXOpeningElement(node) {
        if (!owns("repeatOptions") && node.name.name === "option" && drawnAt(node, "value") === "weekday") context.report({ node, messageId: "repeatOptions" });
        if (!owns("icon") && (isLastDot(node) || [CLOSE_PATH, SUN_RAYS, MOON].some((path) => path.test(drawnAt(node, "d") ?? "")))) context.report({ node, messageId: "icon" });
      },
      JSXText(node) {
        offlineName(node, [node.value]);
        named(node, [node.value]);
      },
      TemplateLiteral(node) {
        const texts = node.quasis.map((quasi) => quasi.value.cooked ?? quasi.value.raw);
        named(node, texts);
        offlineName(node, texts);
        attention(node, texts);
      },
      BinaryExpression(node) {
        if (node.operator === "in" && isStep(node.left)) return step(node);
        if (!EQUALITY.has(node.operator)) return;
        const left = stringOf(node.left);
        const right = stringOf(node.right);
        if ((STEPS.has(left) && isStep(node.right)) || (STEPS.has(right) && isStep(node.left))) step(node);
      },
      CallExpression(node) {
        const keys = context.sourceCode.visitorKeys;
        if (!owns("offline") && calledWith(node, "filter") && holds(node.arguments[0], isOfflineTest, keys)) context.report({ node, messageId: "offline" });
        if (!owns("ranked") && (calledWith(node, "sort") || calledWith(node, "toSorted")) && holds(node.arguments[0], (n) => memberNamed(n, "rank"), keys)) context.report({ node, messageId: "ranked" });
        if (!owns("workspaceIn") && findsWorkspace(node, keys)) context.report({ node, messageId: "workspaceIn" });
        if (!owns("unsaved") && (isNamed(node.callee, "useBlocker") || picksStale(node, keys))) context.report({ node, messageId: "unsaved" });
        if (!owns("pageKey") && isNamed(node.callee, "useLayoutEffect") && node.arguments[0]?.body && holds(node.arguments[0].body, hearsKeys, keys)) context.report({ node, messageId: "pageKey" });
        if (!owns("timeLimit") && abortsLater(node, keys)) context.report({ node, messageId: "timeLimit" });
        const callee = node.callee;
        if (callee.type === "MemberExpression" && !callee.computed && MEMBERSHIP.has(callee.property.name) && node.arguments.some(isStep)) step(node);
      },
      MemberExpression(node) {
        const name = propertyName(node);
        if (name === "selectNodeContents" && !owns("copyCommand")) context.report({ node, messageId: "copyCommand" });
        if (name === "setDragImage" && !owns("reorderGrip")) context.report({ node, messageId: "reorderGrip" });
        if (name === "blockers_read") ready(node);
        if (name === "length" && memberNamed(unwrap(node.object), "blocked_by")) ready(node);
        if (name === "filter" && memberNamed(unwrap(node.object), "ready")) ready(node);
        if (node.computed && isStep(node.property)) step(node);
      },
      TSTypeParameterInstantiation(node) {
        const holder = node.parent.type === "NewExpression" ? node.parent.callee : node.parent.typeName;
        if (!owns("listeners") && holder?.name === "Set" && node.params.some(isListener)) context.report({ node, messageId: "listeners" });
      },
      LogicalExpression(node) {
        if (node.parent.type === "LogicalExpression" && node.parent.operator === node.operator) return;
        const tests = chain(node, node.operator);
        endedBySubject(node, tests);
        if (!owns("sendsNow") && sendChord(tests, context.sourceCode.visitorKeys)) context.report({ node, messageId: "sendsNow" });
        const values = tests.map(comparison).flatMap((found) => (found ? [found.value] : []));
        if (values.includes("unreachable") && values.includes("offline")) relay(node);
        if (node.operator === "&&" && !owns("checksPending") && tests.some((test) => comparesMember(test, "pending", "checks")) && tests.some((test) => comparesMember(test, "open", "state")))
          context.report({ node, messageId: "checksPending" });
        if (node.operator === "||" && !owns("quietGlyph") && bySubject(tests.map(comparison)).some(holdsQuiet)) context.report({ node, messageId: "quietGlyph" });
        if (node.operator === "&&" && !owns("releases")) {
          const mentions = (name) => tests.some((test) => holds(test, (n) => memberNamed(n, name), context.sourceCode.visitorKeys));
          if (mentions("listed") && mentions("update_ready")) context.report({ node, messageId: "releases" });
        }
      },
      ConditionalExpression(node) {
        if (!owns("lineCounts") && colorsRemoved(node)) context.report({ node, messageId: "lineCounts" });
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
        if (!owns("quietGlyph") && texts.length === QUIET.length && holdsQuiet(texts)) context.report({ node, messageId: "quietGlyph" });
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
