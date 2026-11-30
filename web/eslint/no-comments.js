const directive = /^\s*(eslint-|eslint\s|global\s|@ts-|@vitest-environment\s|\/\s*<reference\s)/;

export default {
  meta: {
    type: "suggestion",
    docs: { description: "Foundry code carries no comments: see docs/adr/0001-no-code-comments.md" },
    messages: {
      comment:
        "Foundry code carries no comments (docs/adr/0001-no-code-comments.md). Say it in a name, a type or a test, or record the decision in an ADR.",
    },
    schema: [],
  },
  create(context) {
    return {
      Program() {
        for (const comment of context.sourceCode.getAllComments()) {
          if (!directive.test(comment.value)) {
            context.report({ loc: comment.loc, messageId: "comment" });
          }
        }
      },
    };
  },
};
