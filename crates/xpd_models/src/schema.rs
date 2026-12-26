/// The kind of value that a library class makes or a library function returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Shape {
    Frame,
    Series,
    /// A `DataFrame` or a `Series`.
    FrameOrSeries,
    Index,
    /// A `GroupBy`, `Resampler` or window.
    Grouped,
    Lazy,
    Array,
    Estimator,
    Figure,
}

/// What a call or an attribute evaluates to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Returns {
    Shape(Shape),
    /// The kind of value that the method was called on.
    Receiver,
    /// `pandas.concat`: a frame or a series, by its parts and its `axis`.
    Concat,
    /// `reset_index`: the receiver's kind with `drop=True`, and otherwise a frame.
    Reset,
    /// `MultiIndex.levels`: an index once it is subscripted.
    Levels,
}

/// The library that a model describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Library {
    Builtins,
    Numpy,
    Pandas,
    Plotly,
    Polars,
    Scipy,
    Sklearn,
}

/// A function of a library that returns a modelled value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Function {
    /// The dotted path, such as `pandas.read_csv`.
    pub name: &'static str,
    pub library: Library,
    pub returns: Returns,
    /// Keywords that make the call return something else.
    pub unless: &'static [&'static str],
}

/// A class of a library, or a function that a library documents as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Class {
    /// The dotted path, such as `pandas.DataFrame`.
    pub name: &'static str,
    pub library: Library,
    pub shape: Shape,
}

/// A method or an attribute of the values of one shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Member {
    pub library: Library,
    pub name: &'static str,
    pub on: Shape,
    pub returns: Returns,
    /// Keywords that make the call return something else.
    pub unless: &'static [&'static str],
}

/// The element type of an array, as exactly as the code shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dtype {
    Bool,
    Int,
    /// A real float of any width, such as `float32`.
    RealFloat,
    /// A Python `float`, `np.float64`, or the default float dtype of `NumPy`.
    Float64,
    /// An integer or a real float.
    Real,
}

/// Where a call takes a yes-or-no property of its result from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flag {
    Always,
    Never,
    /// The first argument, or the receiver of a method, has the property.
    Argument,
    /// Either of the first two arguments has the property.
    BothArguments,
    /// Any non-`None` operand of `clip` has the property.
    Clip,
    /// The call passes a shape.
    Shape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtypeRule {
    Is(Dtype),
    Argument,
    /// The float dtype that a ufunc gives for the dtype of its argument.
    Promoted,
    /// The dtype of the second argument, a fill value.
    Fill,
    /// The dtype that an arithmetic operation on the first two arguments gives.
    BothArguments,
    /// The float dtype that a binary ufunc gives for the dtypes of its first two arguments.
    PromotedBoth,
    /// The dtype that `clip` gives from its non-`None` operands.
    Clip,
    /// The dtype that the first argument names.
    Cast,
    /// The `dtype=` argument, without which nothing is known about the result.
    Keyword,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NdimRule {
    Is(u8),
    Argument,
    SecondArgument,
    /// Broadcast dimensions of the first two arguments.
    BothArguments,
    /// Broadcast dimensions of the non-`None` operands of `clip`.
    Clip,
    /// The argument's, and two when that is unknown.
    ArgumentOrMatrix,
    /// The length of the shape that the first argument spells out.
    Shape,
    /// One without `axis=`, and otherwise the argument's.
    FlatWithoutAxis,
    /// The nesting of a list literal, and otherwise the argument's.
    Literal,
}

/// What a `NumPy` call or array method makes from its arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArrayTransfer {
    /// The dotted path of a function, such as `numpy.linalg.inv`, or the name of a method.
    pub name: &'static str,
    /// The place in the returned tuple, for a function that returns several arrays.
    pub slot: Option<u8>,
    pub array: Flag,
    pub sequence: Flag,
    pub dtype: DtypeRule,
    /// Whether a `dtype=` argument decides the dtype.
    pub dtype_keyword: bool,
    pub ndim: NdimRule,
    pub finite: Flag,
    /// The dimensions that the first argument must be known to have.
    pub requires_ndim: Option<u8>,
}
