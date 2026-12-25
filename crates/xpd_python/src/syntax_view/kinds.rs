//! The node kinds and fields that a [`SyntaxView`](super::SyntaxView) can hold, under their
//! `tree-sitter-python` names.

macro_rules! kinds {
    (named { $($named:ident = $named_name:literal,)* } tokens { $($token:ident = $token_name:literal,)* }) => {
        /// The kind of a [`SyntaxNode`](super::SyntaxNode).
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        #[repr(u16)]
        pub enum SynKind {
            $($named,)*
            $($token,)*
        }

        impl SynKind {
            /// Every kind, at the position of its number.
            pub const ALL: &[Self] = &[$(Self::$named,)* $(Self::$token,)*];
            const NAMES: &[&str] = &[$($named_name,)* $($token_name,)*];
            const NAMED_COUNT: usize = [$($named_name,)*].len();
        }
    };
}

kinds! {
    named {
        Module = "module",
        ImportStatement = "import_statement",
        ImportPrefix = "import_prefix",
        RelativeImport = "relative_import",
        FutureImportStatement = "future_import_statement",
        ImportFromStatement = "import_from_statement",
        AliasedImport = "aliased_import",
        WildcardImport = "wildcard_import",
        PrintStatement = "print_statement",
        Chevron = "chevron",
        AssertStatement = "assert_statement",
        ExpressionStatement = "expression_statement",
        NamedExpression = "named_expression",
        ReturnStatement = "return_statement",
        DeleteStatement = "delete_statement",
        RaiseStatement = "raise_statement",
        PassStatement = "pass_statement",
        BreakStatement = "break_statement",
        ContinueStatement = "continue_statement",
        IfStatement = "if_statement",
        ElifClause = "elif_clause",
        ElseClause = "else_clause",
        MatchStatement = "match_statement",
        CaseClause = "case_clause",
        ForStatement = "for_statement",
        WhileStatement = "while_statement",
        TryStatement = "try_statement",
        ExceptClause = "except_clause",
        FinallyClause = "finally_clause",
        WithStatement = "with_statement",
        WithClause = "with_clause",
        WithItem = "with_item",
        FunctionDefinition = "function_definition",
        Parameters = "parameters",
        LambdaParameters = "lambda_parameters",
        ListSplat = "list_splat",
        DictionarySplat = "dictionary_splat",
        GlobalStatement = "global_statement",
        NonlocalStatement = "nonlocal_statement",
        ExecStatement = "exec_statement",
        TypeAliasStatement = "type_alias_statement",
        ClassDefinition = "class_definition",
        TypeParameter = "type_parameter",
        ArgumentList = "argument_list",
        DecoratedDefinition = "decorated_definition",
        Decorator = "decorator",
        Block = "block",
        ExpressionList = "expression_list",
        DottedName = "dotted_name",
        CasePattern = "case_pattern",
        UnionPattern = "union_pattern",
        DictPattern = "dict_pattern",
        KeywordPattern = "keyword_pattern",
        SplatPattern = "splat_pattern",
        ClassPattern = "class_pattern",
        ComplexPattern = "complex_pattern",
        TuplePattern = "tuple_pattern",
        ListPattern = "list_pattern",
        DefaultParameter = "default_parameter",
        TypedDefaultParameter = "typed_default_parameter",
        ListSplatPattern = "list_splat_pattern",
        DictionarySplatPattern = "dictionary_splat_pattern",
        AsPattern = "as_pattern",
        AsPatternTarget = "as_pattern_target",
        NotOperator = "not_operator",
        BooleanOperator = "boolean_operator",
        BinaryOperator = "binary_operator",
        UnaryOperator = "unary_operator",
        ComparisonOperator = "comparison_operator",
        Lambda = "lambda",
        Assignment = "assignment",
        AugmentedAssignment = "augmented_assignment",
        PatternList = "pattern_list",
        Yield = "yield",
        Attribute = "attribute",
        Subscript = "subscript",
        Slice = "slice",
        Ellipsis = "ellipsis",
        Call = "call",
        TypedParameter = "typed_parameter",
        Type = "type",
        SplatType = "splat_type",
        GenericType = "generic_type",
        UnionType = "union_type",
        ConstrainedType = "constrained_type",
        MemberType = "member_type",
        KeywordArgument = "keyword_argument",
        List = "list",
        Set = "set",
        Tuple = "tuple",
        Dictionary = "dictionary",
        Pair = "pair",
        ListComprehension = "list_comprehension",
        DictionaryComprehension = "dictionary_comprehension",
        SetComprehension = "set_comprehension",
        GeneratorExpression = "generator_expression",
        ParenthesizedExpression = "parenthesized_expression",
        ForInClause = "for_in_clause",
        IfClause = "if_clause",
        ConditionalExpression = "conditional_expression",
        ConcatenatedString = "concatenated_string",
        String = "string",
        StringStart = "string_start",
        StringContent = "string_content",
        StringEnd = "string_end",
        Interpolation = "interpolation",
        EscapeSequence = "escape_sequence",
        EscapeInterpolation = "escape_interpolation",
        FormatSpecifier = "format_specifier",
        FormatExpression = "format_expression",
        TypeConversion = "type_conversion",
        Integer = "integer",
        Float = "float",
        Identifier = "identifier",
        True = "true",
        False = "false",
        NoneLiteral = "none",
        Await = "await",
        Comment = "comment",
        LineContinuation = "line_continuation",
        PositionalSeparator = "positional_separator",
        KeywordSeparator = "keyword_separator",
    }
    tokens {
        TokenLeftParen = "(",
        TokenRightParen = ")",
        TokenLeftBracket = "[",
        TokenRightBracket = "]",
        TokenLeftBrace = "{",
        TokenRightBrace = "}",
        TokenColon = ":",
        TokenComma = ",",
        TokenSemicolon = ";",
        TokenDot = ".",
        TokenPlus = "+",
        TokenMinus = "-",
        TokenStar = "*",
        TokenSlash = "/",
        TokenPipe = "|",
        TokenAmpersand = "&",
        TokenLess = "<",
        TokenGreater = ">",
        TokenEqual = "=",
        TokenPercent = "%",
        TokenEqualEqual = "==",
        TokenNotEqual = "!=",
        TokenLessEqual = "<=",
        TokenGreaterEqual = ">=",
        TokenTilde = "~",
        TokenCaret = "^",
        TokenLeftShift = "<<",
        TokenRightShift = ">>",
        TokenDoubleStar = "**",
        TokenDoubleStarEqual = "**=",
        TokenPlusEqual = "+=",
        TokenMinusEqual = "-=",
        TokenStarEqual = "*=",
        TokenSlashEqual = "/=",
        TokenPercentEqual = "%=",
        TokenAmpersandEqual = "&=",
        TokenPipeEqual = "|=",
        TokenCaretEqual = "^=",
        TokenLeftShiftEqual = "<<=",
        TokenRightShiftEqual = ">>=",
        TokenDoubleSlash = "//",
        TokenDoubleSlashEqual = "//=",
        TokenColonEqual = ":=",
        TokenAt = "@",
        TokenAtEqual = "@=",
        TokenArrow = "->",
        TokenAnd = "and",
        TokenAs = "as",
        TokenAssert = "assert",
        TokenAsync = "async",
        TokenAwait = "await",
        TokenBreak = "break",
        TokenCase = "case",
        TokenClass = "class",
        TokenContinue = "continue",
        TokenDef = "def",
        TokenDel = "del",
        TokenElif = "elif",
        TokenElse = "else",
        TokenExcept = "except",
        TokenFinally = "finally",
        TokenFor = "for",
        TokenFrom = "from",
        TokenGlobal = "global",
        TokenIf = "if",
        TokenImport = "import",
        TokenIn = "in",
        TokenIs = "is",
        TokenIsNot = "is not",
        TokenLambda = "lambda",
        TokenMatch = "match",
        TokenNonlocal = "nonlocal",
        TokenNot = "not",
        TokenNotIn = "not in",
        TokenOr = "or",
        TokenPass = "pass",
        TokenRaise = "raise",
        TokenReturn = "return",
        TokenTry = "try",
        TokenType = "type",
        TokenWhile = "while",
        TokenWith = "with",
        TokenYield = "yield",
        TokenFuture = "__future__",
        TokenUnderscore = "_",
        TokenUnknown = "?",
    }
}

impl SynKind {
    pub const fn id(self) -> u16 {
        self as u16
    }

    /// The name of the kind in the `tree-sitter-python` grammar.
    pub fn name(self) -> &'static str {
        Self::NAMES[usize::from(self.id())]
    }

    /// Whether the grammar names the kind. Punctuation and keywords have no named kind.
    pub const fn is_named(self) -> bool {
        (self as usize) < Self::NAMED_COUNT
    }
}

/// The named kind that the grammar calls `name`.
pub fn kind_id(name: &str) -> Option<SynKind> {
    SynKind::ALL
        .iter()
        .copied()
        .find(|kind| kind.is_named() && kind.name() == name)
}

macro_rules! fields {
    ($($field:ident = $name:literal,)*) => {
        /// The role of a [`SyntaxNode`](super::SyntaxNode) in its parent.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        #[repr(u8)]
        pub enum SynField {
            /// The parent gives the node no name.
            None = 0,
            $($field,)*
        }

        impl SynField {
            /// Every field, at the position of its number.
            pub const ALL: &[Self] = &[Self::None, $(Self::$field,)*];
            const NAMES: &[&str] = &["", $($name,)*];
        }
    };
}

fields! {
    Alias = "alias",
    Alternative = "alternative",
    Argument = "argument",
    Arguments = "arguments",
    Attribute = "attribute",
    Body = "body",
    Cause = "cause",
    Code = "code",
    Condition = "condition",
    Consequence = "consequence",
    Definition = "definition",
    Expression = "expression",
    FormatSpecifier = "format_specifier",
    Function = "function",
    Guard = "guard",
    Key = "key",
    Left = "left",
    ModuleName = "module_name",
    Name = "name",
    Object = "object",
    Operator = "operator",
    Operators = "operators",
    Parameters = "parameters",
    ReturnType = "return_type",
    Right = "right",
    Subject = "subject",
    Subscript = "subscript",
    Superclasses = "superclasses",
    Type = "type",
    TypeConversion = "type_conversion",
    TypeParameters = "type_parameters",
    Value = "value",
}

impl SynField {
    pub const fn id(self) -> u8 {
        self as u8
    }

    /// The name of the field in the `tree-sitter-python` grammar.
    pub fn name(self) -> &'static str {
        Self::NAMES[usize::from(self.id())]
    }
}

/// The field that the grammar calls `name`.
pub fn field_id(name: &str) -> Option<SynField> {
    SynField::ALL
        .iter()
        .copied()
        .find(|field| *field != SynField::None && field.name() == name)
}
