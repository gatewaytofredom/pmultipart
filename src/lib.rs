//! Zero-dependency Rust/PyO3 (`cp39-abi3`, `gil_used = false`) core for `pmultipart`.

pub mod decoders;
pub mod options;
pub mod simd;

use pyo3::exceptions::{PyTypeError, PyValueError};
use pyo3::prelude::*;
use pyo3::types::{PyByteArray, PyBytes, PyDict, PyString};

use crate::decoders::{decode_base64_block as rust_decode_b64, decode_qp as rust_decode_qp};
use crate::options::parse_options_header_bytes;
use crate::simd::{find_byte, find_subslice, rfind_byte, validate_token_chars};

const FLAG_PART_BOUNDARY: u8 = 1;
const FLAG_LAST_BOUNDARY: u8 = 2;

const MAX_BOUNDARY_LENGTH: usize = 256;

// Querystring states
const QS_BEFORE_FIELD: u8 = 0;
const QS_FIELD_NAME: u8 = 1;
const QS_FIELD_DATA: u8 = 2;

// Multipart states
const MP_START: u8 = 0;
const MP_START_BOUNDARY: u8 = 1;
const MP_HEADER_FIELD_START: u8 = 2;
const MP_HEADER_FIELD: u8 = 3;
const MP_HEADER_VALUE_START: u8 = 4;
const MP_HEADER_VALUE: u8 = 5;
const MP_HEADER_VALUE_ALMOST_DONE: u8 = 6;
const MP_HEADERS_ALMOST_DONE: u8 = 7;
const MP_PART_DATA_START: u8 = 8;
const MP_PART_DATA: u8 = 9;
// 10 = PART_DATA_END (unused in loop, kept for enum parity)
const MP_END_BOUNDARY: u8 = 11;
const MP_END: u8 = 12;
const MP_BOUNDARY_PADDING: u8 = 13;

fn raise_parse_error(py: Python<'_>, cls_name: &str, msg: &str, offset: Option<usize>) -> PyErr {
    match PyModule::import(py, "pmultipart.exceptions") {
        Ok(m) => match m.getattr(cls_name) {
            Ok(cls) => {
                let res = if let Some(off) = offset {
                    let kwargs = PyDict::new(py);
                    let _ = kwargs.set_item("offset", off as isize);
                    cls.call((msg,), Some(&kwargs))
                } else {
                    cls.call1((msg,))
                };
                match res {
                    Ok(exc) => PyErr::from_value(exc),
                    Err(e) => e,
                }
            }
            Err(e) => e,
        },
        Err(e) => e,
    }
}

fn encode_latin1(s: &str) -> PyResult<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len());
    for ch in s.chars() {
        let code = ch as u32;
        if code > 0xFF {
            return Err(PyValueError::new_err(format!(
                "'latin-1' codec can't encode character '\\u{:04x}'",
                code
            )));
        }
        out.push(code as u8);
    }
    Ok(out)
}

enum InputData<'py> {
    Bytes(Bound<'py, PyBytes>),
    OwnedFromByteArray(Vec<u8>, Bound<'py, PyAny>),
}

impl<'py> InputData<'py> {
    fn from_py(obj: &Bound<'py, PyAny>) -> PyResult<Self> {
        if let Ok(b) = obj.cast::<PyBytes>() {
            Ok(InputData::Bytes(b.clone()))
        } else if let Ok(ba) = obj.cast::<PyByteArray>() {
            Ok(InputData::OwnedFromByteArray(ba.to_vec(), obj.clone()))
        } else {
            Err(PyTypeError::new_err(format!(
                "Expected bytes or bytearray, got {}",
                obj.get_type().name()?
            )))
        }
    }

    fn as_slice(&self) -> &[u8] {
        match self {
            InputData::Bytes(b) => b.as_bytes(),
            InputData::OwnedFromByteArray(v, _) => v.as_slice(),
        }
    }

    fn as_py_obj(&self) -> &Bound<'py, PyAny> {
        match self {
            InputData::Bytes(b) => b.as_any(),
            InputData::OwnedFromByteArray(_, obj) => obj,
        }
    }
}

fn validate_max_size_setter(obj: &Bound<'_, PyAny>) -> PyResult<f64> {
    if let Ok(v) = obj.extract::<f64>() {
        if v.is_nan() || v < 0.0 {
            return Err(PyValueError::new_err(format!(
                "max_size must be a non-negative number, not {}",
                obj.repr()?
            )));
        }
        return Ok(v);
    }
    Err(PyValueError::new_err(format!(
        "max_size must be a non-negative number, not {}",
        obj.repr()?
    )))
}

fn state_enum(py: Python<'_>, enum_name: &str, val: u8) -> PyResult<Py<PyAny>> {
    let m = PyModule::import(py, "pmultipart.multipart")?;
    let cls = m.getattr(enum_name)?;
    Ok(cls.call1((val,))?.unbind())
}

fn validate_max_size(obj: &Bound<'_, PyAny>) -> PyResult<f64> {
    if let Ok(v) = obj.extract::<f64>() {
        if v.is_nan() || v < 1.0 {
            return Err(PyValueError::new_err(format!(
                "max_size must be a positive number, not {}",
                obj.repr()?
            )));
        }
        return Ok(v);
    }
    Err(PyValueError::new_err(format!(
        "max_size must be a positive number, not {}",
        obj.repr()?
    )))
}

#[inline]
fn call_event(cb: &Option<Py<PyAny>>, py: Python<'_>) -> PyResult<()> {
    if let Some(ref func) = cb {
        func.bind(py).call0()?;
    }
    Ok(())
}

#[inline]
fn call_data(
    cb: &Option<Py<PyAny>>,
    py: Python<'_>,
    data_obj: &Bound<'_, PyAny>,
    start: usize,
    end: usize,
) -> PyResult<()> {
    if start == end {
        return Ok(());
    }
    if let Some(ref func) = cb {
        func.bind(py).call1((data_obj, start, end))?;
    }
    Ok(())
}

fn get_cb(callbacks: &Py<PyDict>, py: Python<'_>, key: &str) -> PyResult<Option<Py<PyAny>>> {
    let dict = callbacks.bind(py);
    match dict.get_item(key)? {
        Some(v) if !v.is_none() => Ok(Some(v.unbind())),
        _ => Ok(None),
    }
}

/// Parse a Content-Type or Content-Disposition header into `(content_type, parameters)`.
#[pyfunction]
#[pyo3(signature = (value))]
fn parse_options_header<'py>(
    py: Python<'py>,
    value: Option<&Bound<'py, PyAny>>,
) -> PyResult<(Bound<'py, PyBytes>, Bound<'py, PyDict>)> {
    let Some(val) = value else {
        return Ok((PyBytes::new(py, b""), PyDict::new(py)));
    };
    if val.is_none() {
        return Ok((PyBytes::new(py, b""), PyDict::new(py)));
    }
    let raw_cow: std::borrow::Cow<'_, [u8]> = if let Ok(s) = val.cast::<PyString>() {
        let cow = s.to_cow()?;
        std::borrow::Cow::Owned(encode_latin1(cow.as_ref())?)
    } else if let Ok(b) = val.cast::<PyBytes>() {
        std::borrow::Cow::Borrowed(b.as_bytes())
    } else if let Ok(ba) = val.cast::<PyByteArray>() {
        std::borrow::Cow::Owned(ba.to_vec())
    } else {
        return Err(PyTypeError::new_err(format!(
            "Expected str, bytes, or None, got {}",
            val.get_type().name()?
        )));
    };

    if raw_cow.is_empty() {
        return Ok((PyBytes::new(py, b""), PyDict::new(py)));
    }

    let (ctype, params) = parse_options_header_bytes(raw_cow.as_ref());
    let py_dict = PyDict::new(py);
    for (k, v) in params {
        py_dict.set_item(PyBytes::new(py, &k), PyBytes::new(py, &v))?;
    }
    Ok((PyBytes::new(py, &ctype), py_dict))
}

/// Decode a multiple-of-4 base64 block, raising `DecodeError` on invalid input.
#[pyfunction]
fn decode_base64_block<'py>(py: Python<'py>, data: &[u8]) -> PyResult<Bound<'py, PyBytes>> {
    match rust_decode_b64(data) {
        Ok(decoded) => Ok(PyBytes::new(py, &decoded)),
        Err(_) => Err(raise_parse_error(
            py,
            "DecodeError",
            "There was an error raised while decoding base64-encoded data.",
            None,
        )),
    }
}

/// Decode quoted-printable bytes.
#[pyfunction]
fn decode_qp<'py>(py: Python<'py>, data: &[u8]) -> Bound<'py, PyBytes> {
    let decoded = rust_decode_qp(data);
    PyBytes::new(py, &decoded)
}

/// Base class for all parsers.
#[pyclass(subclass, module = "pmultipart._pmultipart")]
pub struct BaseParser {
    #[pyo3(get, set)]
    pub callbacks: Py<PyDict>,
}

#[pymethods]
impl BaseParser {
    #[new]
    fn new(py: Python<'_>) -> Self {
        Self {
            callbacks: PyDict::new(py).unbind(),
        }
    }

    #[pyo3(signature = (name, data=None, start=None, end=None))]
    fn callback(
        &self,
        py: Python<'_>,
        name: &str,
        data: Option<&Bound<'_, PyAny>>,
        start: Option<usize>,
        end: Option<usize>,
    ) -> PyResult<()> {
        let key = format!("on_{name}");
        let Some(func) = get_cb(&self.callbacks, py, &key)? else {
            return Ok(());
        };
        if let Some(d) = data {
            if let (Some(s), Some(e)) = (start, end) {
                if s == e {
                    return Ok(());
                }
            }
            func.bind(py).call1((d, start, end))?;
        } else {
            func.bind(py).call0()?;
        }
        Ok(())
    }

    fn set_callback(
        &self,
        py: Python<'_>,
        name: &str,
        new_func: Option<Bound<'_, PyAny>>,
    ) -> PyResult<()> {
        let key = format!("on_{name}");
        let dict = self.callbacks.bind(py);
        match new_func {
            Some(f) if !f.is_none() => dict.set_item(key, f)?,
            _ => {
                if dict.contains(&key)? {
                    dict.del_item(key)?;
                }
            }
        }
        Ok(())
    }

    fn close(&self) {}

    fn finalize(&self) {}

    fn __repr__(slf: &Bound<'_, Self>) -> PyResult<String> {
        let name = slf.get_type().name()?;
        Ok(format!("{name}()"))
    }
}

/// Streaming octet-stream parser.
#[pyclass(extends = BaseParser, module = "pmultipart._pmultipart")]
pub struct OctetStreamParser {
    started: bool,
    max_size_f64: f64,
    max_size: Py<PyAny>,
    current_size: usize,
}

#[pymethods]
impl OctetStreamParser {
    #[getter]
    fn max_size(&self, py: Python<'_>) -> Py<PyAny> {
        self.max_size.clone_ref(py)
    }

    #[setter]
    fn set_max_size(&mut self, value: Bound<'_, PyAny>) -> PyResult<()> {
        self.max_size_f64 = validate_max_size_setter(&value)?;
        self.max_size = value.unbind();
        Ok(())
    }
    #[new]
    #[pyo3(signature = (callbacks=None, max_size=None))]
    fn new(
        py: Python<'_>,
        callbacks: Option<Bound<'_, PyDict>>,
        max_size: Option<Bound<'_, PyAny>>,
    ) -> PyResult<(Self, BaseParser)> {
        let (max_f64, max_obj) = match max_size {
            Some(m) => (validate_max_size(&m)?, m.unbind()),
            None => (
                f64::INFINITY,
                f64::INFINITY.into_pyobject(py)?.into_any().unbind(),
            ),
        };
        let cb_dict = match callbacks {
            Some(d) => d.unbind(),
            None => PyDict::new(py).unbind(),
        };
        Ok((
            Self {
                started: false,
                max_size_f64: max_f64,
                max_size: max_obj,
                current_size: 0,
            },
            BaseParser { callbacks: cb_dict },
        ))
    }

    fn write(
        mut slf: PyRefMut<'_, Self>,
        py: Python<'_>,
        data: &Bound<'_, PyAny>,
    ) -> PyResult<usize> {
        let input = InputData::from_py(data)?;
        let cb_dict = slf.as_super().callbacks.clone_ref(py);

        if !slf.started {
            slf.started = true;
            let on_start = get_cb(&cb_dict, py, "on_start")?;
            call_event(&on_start, py)?;
        }

        let mut data_len = input.as_slice().len();
        if (slf.current_size as f64) + (data_len as f64) > slf.max_size_f64 {
            data_len = (slf.max_size_f64 - slf.current_size as f64).max(0.0) as usize;
        }

        slf.current_size += data_len;
        let on_data = get_cb(&cb_dict, py, "on_data")?;
        call_data(&on_data, py, input.as_py_obj(), 0, data_len)?;
        Ok(data_len)
    }

    fn finalize(slf: PyRef<'_, Self>, py: Python<'_>) -> PyResult<()> {
        let cb_dict = slf.as_super().callbacks.clone_ref(py);
        let on_end = get_cb(&cb_dict, py, "on_end")?;
        call_event(&on_end, py)
    }

    fn __repr__(&self) -> &'static str {
        "OctetStreamParser()"
    }
}

/// Streaming querystring (`application/x-www-form-urlencoded`) parser.
#[pyclass(extends = BaseParser, module = "pmultipart._pmultipart")]
pub struct QuerystringParser {
    state: u8,
    found_sep: bool,
    max_size_f64: f64,
    max_size: Py<PyAny>,
    current_size: usize,
    #[pyo3(get, set)]
    pub strict_parsing: bool,
}

#[pymethods]
impl QuerystringParser {
    #[getter]
    fn state(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        state_enum(py, "QuerystringState", self.state)
    }

    #[setter]
    fn set_state(&mut self, value: u8) {
        self.state = value;
    }

    #[getter]
    fn max_size(&self, py: Python<'_>) -> Py<PyAny> {
        self.max_size.clone_ref(py)
    }

    #[setter]
    fn set_max_size(&mut self, value: Bound<'_, PyAny>) -> PyResult<()> {
        self.max_size_f64 = validate_max_size_setter(&value)?;
        self.max_size = value.unbind();
        Ok(())
    }
    #[new]
    #[pyo3(signature = (callbacks=None, strict_parsing=false, max_size=None))]
    fn new(
        py: Python<'_>,
        callbacks: Option<Bound<'_, PyDict>>,
        strict_parsing: bool,
        max_size: Option<Bound<'_, PyAny>>,
    ) -> PyResult<(Self, BaseParser)> {
        let (max_f64, max_obj) = match max_size {
            Some(m) => (validate_max_size(&m)?, m.unbind()),
            None => (
                f64::INFINITY,
                f64::INFINITY.into_pyobject(py)?.into_any().unbind(),
            ),
        };
        let cb_dict = match callbacks {
            Some(d) => d.unbind(),
            None => PyDict::new(py).unbind(),
        };
        Ok((
            Self {
                state: QS_BEFORE_FIELD,
                found_sep: false,
                max_size_f64: max_f64,
                max_size: max_obj,
                current_size: 0,
                strict_parsing,
            },
            BaseParser { callbacks: cb_dict },
        ))
    }

    fn write(
        mut slf: PyRefMut<'_, Self>,
        py: Python<'_>,
        data: &Bound<'_, PyAny>,
    ) -> PyResult<usize> {
        let input = InputData::from_py(data)?;
        let bytes = input.as_slice();
        let data_obj = input.as_py_obj();

        let mut length = bytes.len();
        if (slf.current_size as f64) + (length as f64) > slf.max_size_f64 {
            length = (slf.max_size_f64 - slf.current_size as f64).max(0.0) as usize;
        }

        let cb_dict = slf.as_super().callbacks.clone_ref(py);
        let on_field_start = get_cb(&cb_dict, py, "on_field_start")?;
        let on_field_name = get_cb(&cb_dict, py, "on_field_name")?;
        let on_field_data = get_cb(&cb_dict, py, "on_field_data")?;
        let on_field_end = get_cb(&cb_dict, py, "on_field_end")?;

        let mut state = slf.state;
        let strict_parsing = slf.strict_parsing;
        let mut found_sep = slf.found_sep;

        let mut i: isize = 0;
        let len_isize = length as isize;
        let mut sep_pos: isize = -1;

        while i < len_isize {
            let ui = i as usize;
            match state {
                QS_BEFORE_FIELD => {
                    if bytes[ui] == b'&' {
                        if found_sep {
                            if strict_parsing {
                                slf.state = state;
                                slf.found_sep = found_sep;
                                return Err(raise_parse_error(
                                    py,
                                    "QuerystringParseError",
                                    &format!("Skipping duplicate ampersand at {ui}"),
                                    Some(ui),
                                ));
                            }
                        } else {
                            found_sep = true;
                        }
                    } else {
                        call_event(&on_field_start, py)?;
                        i -= 1;
                        state = QS_FIELD_NAME;
                        found_sep = false;
                    }
                }
                QS_FIELD_NAME => {
                    sep_pos = find_byte(&bytes[ui..length], b'&')
                        .map(|o| (ui + o) as isize)
                        .unwrap_or(-1);
                    let search_end = if sep_pos != -1 {
                        sep_pos as usize
                    } else {
                        length
                    };
                    let equals_pos = find_byte(&bytes[ui..search_end], b'=').map(|o| ui + o);

                    if let Some(eq) = equals_pos {
                        call_data(&on_field_name, py, data_obj, ui, eq)?;
                        i = eq as isize;
                        state = QS_FIELD_DATA;
                    } else if !strict_parsing {
                        if sep_pos != -1 {
                            let sp = sep_pos as usize;
                            call_data(&on_field_name, py, data_obj, ui, sp)?;
                            call_event(&on_field_end, py)?;
                            i = sep_pos - 1;
                            state = QS_BEFORE_FIELD;
                        } else {
                            call_data(&on_field_name, py, data_obj, ui, length)?;
                            i = len_isize;
                        }
                    } else if sep_pos != -1 {
                        slf.state = state;
                        slf.found_sep = found_sep;
                        return Err(raise_parse_error(
                            py,
                            "QuerystringParseError",
                            &format!(
                                "When strict_parsing is True, we require an equals sign in all field chunks. Did not find one in the chunk that starts at {ui}"
                            ),
                            Some(ui),
                        ));
                    } else {
                        call_data(&on_field_name, py, data_obj, ui, length)?;
                        i = len_isize;
                    }
                }
                QS_FIELD_DATA => {
                    if sep_pos < i {
                        sep_pos = find_byte(&bytes[ui..length], b'&')
                            .map(|o| (ui + o) as isize)
                            .unwrap_or(-1);
                    }
                    if sep_pos != -1 {
                        let sp = sep_pos as usize;
                        call_data(&on_field_data, py, data_obj, ui, sp)?;
                        call_event(&on_field_end, py)?;

                        if sp + 1 < length && bytes[sp + 1] != b'&' {
                            call_event(&on_field_start, py)?;
                            i = sep_pos;
                            state = QS_FIELD_NAME;
                        } else {
                            i = sep_pos - 1;
                            state = QS_BEFORE_FIELD;
                        }
                    } else {
                        call_data(&on_field_data, py, data_obj, ui, length)?;
                        i = len_isize;
                    }
                }
                _ => {
                    return Err(raise_parse_error(
                        py,
                        "QuerystringParseError",
                        &format!("Reached an unknown state {state} at {ui}"),
                        Some(ui),
                    ));
                }
            }
            i += 1;
        }

        slf.state = state;
        slf.found_sep = found_sep;
        slf.current_size += length;
        Ok(length)
    }

    fn finalize(slf: PyRef<'_, Self>, py: Python<'_>) -> PyResult<()> {
        let cb_dict = slf.as_super().callbacks.clone_ref(py);
        if slf.state == QS_FIELD_DATA || slf.state == QS_FIELD_NAME {
            let on_field_end = get_cb(&cb_dict, py, "on_field_end")?;
            call_event(&on_field_end, py)?;
        }
        let on_end = get_cb(&cb_dict, py, "on_end")?;
        call_event(&on_end, py)
    }

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let strict = if self.strict_parsing { "True" } else { "False" };
        let max_repr = self.max_size.bind(py).repr()?;
        Ok(format!(
            "QuerystringParser(strict_parsing={strict}, max_size={max_repr})"
        ))
    }
}

struct Marks {
    header_field: Option<isize>,
    header_value: Option<isize>,
    part_data: Option<isize>,
}

/// Streaming `multipart/form-data` parser with SIMD boundary & header scanning.
#[pyclass(extends = BaseParser, module = "pmultipart._pmultipart")]
pub struct MultipartParser {
    state: u8,
    #[pyo3(get, set)]
    pub index: usize,
    #[pyo3(get, set)]
    pub flags: u8,
    boundary_vec: Vec<u8>,
    #[pyo3(get)]
    pub boundary: Py<PyBytes>,
    max_size_f64: f64,
    max_size: Py<PyAny>,
    current_size: usize,
    #[pyo3(get, set)]
    pub max_header_count: usize,
    current_header_count: usize,
    #[pyo3(get, set)]
    pub max_header_size: usize,
    current_header_size: usize,
    marks: Marks,
}

impl MultipartParser {
    #[allow(clippy::too_many_arguments)]
    fn emit_data_callback(
        mark: &mut Option<isize>,
        cb: &Option<Py<PyAny>>,
        py: Python<'_>,
        data_obj: &Bound<'_, PyAny>,
        boundary: &[u8],
        entry_flags: u8,
        end_i: isize,
        length: usize,
        remaining: bool,
    ) -> PyResult<()> {
        let Some(marked_index) = *mark else {
            return Ok(());
        };

        if end_i <= marked_index {
            // Nothing to emit.
        } else if marked_index >= 0 {
            call_data(cb, py, data_obj, marked_index as usize, end_i as usize)?;
        } else {
            let lookbehind_len = (-marked_index) as usize;
            if lookbehind_len <= boundary.len() {
                let lb = PyBytes::new(py, boundary);
                call_data(cb, py, lb.as_any(), 0, lookbehind_len)?;
            } else if entry_flags & FLAG_PART_BOUNDARY != 0 {
                let mut buf = Vec::with_capacity(boundary.len() + 2);
                buf.extend_from_slice(boundary);
                buf.extend_from_slice(b"\r\n");
                let lb = PyBytes::new(py, &buf);
                call_data(cb, py, lb.as_any(), 0, lookbehind_len)?;
            } else if entry_flags & FLAG_LAST_BOUNDARY != 0 {
                let mut buf = Vec::with_capacity(boundary.len() + 4);
                buf.extend_from_slice(boundary);
                buf.extend_from_slice(b"--\r\n");
                let lb = PyBytes::new(py, &buf);
                call_data(cb, py, lb.as_any(), 0, lookbehind_len)?;
            }
            if end_i > 0 {
                call_data(cb, py, data_obj, 0, end_i as usize)?;
            }
        }

        if remaining {
            *mark = Some(end_i - (length as isize));
        } else {
            *mark = None;
        }
        Ok(())
    }
}

#[pymethods]
impl MultipartParser {
    #[getter]
    fn state(&self, py: Python<'_>) -> PyResult<Py<PyAny>> {
        state_enum(py, "MultipartState", self.state)
    }

    #[setter]
    fn set_state(&mut self, value: u8) {
        self.state = value;
    }

    #[getter]
    fn max_size(&self, py: Python<'_>) -> Py<PyAny> {
        self.max_size.clone_ref(py)
    }

    #[setter]
    fn set_max_size(&mut self, value: Bound<'_, PyAny>) -> PyResult<()> {
        self.max_size_f64 = validate_max_size_setter(&value)?;
        self.max_size = value.unbind();
        Ok(())
    }

    #[new]
    #[pyo3(signature = (boundary, callbacks=None, max_size=None, *, max_header_count=8, max_header_size=4224))]
    fn new(
        py: Python<'_>,
        boundary: &Bound<'_, PyAny>,
        callbacks: Option<Bound<'_, PyDict>>,
        max_size: Option<Bound<'_, PyAny>>,
        max_header_count: usize,
        max_header_size: usize,
    ) -> PyResult<(Self, BaseParser)> {
        let b_bytes: Vec<u8> = if let Ok(s) = boundary.cast::<PyString>() {
            encode_latin1(s.to_cow()?.as_ref())?
        } else if let Ok(b) = boundary.cast::<PyBytes>() {
            b.as_bytes().to_vec()
        } else if let Ok(ba) = boundary.cast::<PyByteArray>() {
            ba.to_vec()
        } else {
            return Err(PyTypeError::new_err(format!(
                "boundary must be bytes or str, got {}",
                boundary.get_type().name()?
            )));
        };

        if b_bytes.len() > MAX_BOUNDARY_LENGTH {
            return Err(raise_parse_error(
                py,
                "FormParserError",
                &format!(
                    "Boundary length {} exceeds maximum of {}",
                    b_bytes.len(),
                    MAX_BOUNDARY_LENGTH
                ),
                None,
            ));
        }

        let (max_f64, max_obj) = match max_size {
            Some(m) => (validate_max_size(&m)?, m.unbind()),
            None => (
                f64::INFINITY,
                f64::INFINITY.into_pyobject(py)?.into_any().unbind(),
            ),
        };

        let mut full_boundary = Vec::with_capacity(4 + b_bytes.len());
        full_boundary.extend_from_slice(b"\r\n--");
        full_boundary.extend_from_slice(&b_bytes);
        let py_boundary = PyBytes::new(py, &full_boundary).unbind();

        let cb_dict = match callbacks {
            Some(d) => d.unbind(),
            None => PyDict::new(py).unbind(),
        };

        Ok((
            Self {
                state: MP_START,
                index: 0,
                flags: 0,
                boundary_vec: full_boundary,
                boundary: py_boundary,
                max_size_f64: max_f64,
                max_size: max_obj,
                current_size: 0,
                max_header_count,
                current_header_count: 0,
                max_header_size,
                current_header_size: 0,
                marks: Marks {
                    header_field: None,
                    header_value: None,
                    part_data: None,
                },
            },
            BaseParser { callbacks: cb_dict },
        ))
    }

    fn write(
        mut slf: PyRefMut<'_, Self>,
        py: Python<'_>,
        data: &Bound<'_, PyAny>,
    ) -> PyResult<usize> {
        let input = InputData::from_py(data)?;
        let bytes = input.as_slice();
        let data_obj = input.as_py_obj();

        let mut length = bytes.len();
        if (slf.current_size as f64) + (length as f64) > slf.max_size_f64 {
            length = (slf.max_size_f64 - slf.current_size as f64).max(0.0) as usize;
        }

        let cb_dict = slf.as_super().callbacks.clone_ref(py);
        let on_part_data = get_cb(&cb_dict, py, "on_part_data")?;

        // Fast path: if we are already in MP_PART_DATA with index == 0 and no boundary is found,
        // emit the data and return immediately without looking up the other 8 callbacks or cloning boundary.
        if slf.state == MP_PART_DATA
            && slf.index == 0
            && length > 0
            && find_subslice(&bytes[..length], &slf.boundary_vec).is_none()
        {
            let boundary_len = slf.boundary_vec.len();
            let boundary_first = slf.boundary_vec[0];
            let tail_start = length.saturating_sub(boundary_len - 1);
            let mut new_index = 0;
            if let Some(k_off) = rfind_byte(&bytes[tail_start..length], boundary_first) {
                let k = tail_start + k_off;
                if slf.boundary_vec.starts_with(&bytes[k..length]) {
                    new_index = length - k;
                }
            }
            let entry_flags = slf.flags;
            let boundary_slice = std::mem::take(&mut slf.boundary_vec);
            let mut part_mark = slf.marks.part_data;
            let res = Self::emit_data_callback(
                &mut part_mark,
                &on_part_data,
                py,
                data_obj,
                &boundary_slice,
                entry_flags,
                (length - new_index) as isize,
                length,
                true,
            );
            slf.boundary_vec = boundary_slice;
            slf.marks.part_data = part_mark;
            res?;
            slf.index = new_index;
            slf.current_size += length;
            return Ok(length);
        }

        let on_part_begin = get_cb(&cb_dict, py, "on_part_begin")?;
        let on_part_end = get_cb(&cb_dict, py, "on_part_end")?;
        let on_header_begin = get_cb(&cb_dict, py, "on_header_begin")?;
        let on_header_field = get_cb(&cb_dict, py, "on_header_field")?;
        let on_header_value = get_cb(&cb_dict, py, "on_header_value")?;
        let on_header_end = get_cb(&cb_dict, py, "on_header_end")?;
        let on_headers_finished = get_cb(&cb_dict, py, "on_headers_finished")?;
        let on_end = get_cb(&cb_dict, py, "on_end")?;

        let boundary = slf.boundary_vec.clone();
        let boundary_length = boundary.len();
        let max_header_count = slf.max_header_count;
        let max_header_size = slf.max_header_size;
        let entry_flags = slf.flags;

        let mut state = slf.state;
        let mut index = slf.index;
        let mut flags = slf.flags;
        let mut current_header_count = slf.current_header_count;
        let mut current_header_size = slf.current_header_size;

        let mut i: isize = 0;
        let len_isize = length as isize;

        while i < len_isize {
            let ui = i as usize;
            let c = bytes[ui];

            match state {
                MP_START => {
                    if c == b'\r' || c == b'\n' {
                        match find_byte(&bytes[ui..length], b'-') {
                            Some(off) => {
                                i = (ui + off) as isize;
                                continue;
                            }
                            None => {
                                break;
                            }
                        }
                    }
                    index = 0;
                    state = MP_START_BOUNDARY;
                    i -= 1;
                }
                MP_START_BOUNDARY => {
                    if index == 0 && bytes[ui..length].starts_with(&boundary[2..]) {
                        index = boundary_length - 2;
                        i += index as isize;
                        continue;
                    }
                    if index == boundary_length - 2 {
                        if c == b'-' {
                            state = MP_END_BOUNDARY;
                        } else if c != b'\r' {
                            return Err(raise_parse_error(
                                py,
                                "MultipartParseError",
                                &format!("Did not find CR at end of boundary ({ui})"),
                                Some(ui),
                            ));
                        }
                        index += 1;
                    } else if index == boundary_length - 1 {
                        if c != b'\n' {
                            return Err(raise_parse_error(
                                py,
                                "MultipartParseError",
                                &format!("Did not find LF at end of boundary ({ui})"),
                                Some(ui),
                            ));
                        }
                        index = 0;
                        call_event(&on_part_begin, py)?;
                        current_header_count = 0;
                        current_header_size = 0;
                        state = MP_HEADER_FIELD_START;
                    } else {
                        if c != boundary[index + 2] {
                            return Err(raise_parse_error(
                                py,
                                "MultipartParseError",
                                &format!(
                                    "Expected boundary character {}, got {} at index {}",
                                    boundary[index + 2],
                                    c,
                                    index + 2
                                ),
                                Some(ui),
                            ));
                        }
                        index += 1;
                    }
                }
                MP_HEADER_FIELD_START => {
                    if bytes[ui..length].starts_with(b"\r\n") {
                        call_event(&on_headers_finished, py)?;
                        index = 2;
                        flags = 0;
                        state = MP_PART_DATA_START;
                        i += 2;
                        continue;
                    }
                    index = 0;
                    if c != b'\r' {
                        current_header_count += 1;
                        if current_header_count > max_header_count {
                            return Err(raise_parse_error(
                                py,
                                "MultipartParseError",
                                "Maximum header count exceeded",
                                Some(ui),
                            ));
                        }
                        current_header_size = 0;
                    }
                    slf.marks.header_field = Some(ui as isize);
                    if c != b'\r' {
                        call_event(&on_header_begin, py)?;
                    }
                    state = MP_HEADER_FIELD;
                    i -= 1;
                }
                MP_HEADER_FIELD => {
                    if c == b'\r' && index == 0 {
                        slf.marks.header_field = None;
                        state = MP_HEADERS_ALMOST_DONE;
                        i += 1;
                        continue;
                    }
                    let colon = find_byte(&bytes[ui..length], b':').map(|o| ui + o);
                    let end = colon.unwrap_or(length);
                    let inc = if colon.is_none() {
                        end - ui
                    } else {
                        end - ui + 1
                    };
                    current_header_size += inc;
                    if current_header_size > max_header_size {
                        return Err(raise_parse_error(
                            py,
                            "MultipartParseError",
                            "Maximum header size exceeded",
                            Some(ui),
                        ));
                    }

                    if let Some((bad_off, bad)) = validate_token_chars(&bytes[ui..end]) {
                        let bad_i = ui + bad_off;
                        return Err(raise_parse_error(
                            py,
                            "MultipartParseError",
                            &format!("Found invalid character {bad} in header at {bad_i}"),
                            Some(bad_i),
                        ));
                    }

                    index += end - ui;
                    if let Some(col_pos) = colon {
                        if index == 0 {
                            return Err(raise_parse_error(
                                py,
                                "MultipartParseError",
                                &format!("Found 0-length header at {ui}"),
                                Some(ui),
                            ));
                        }
                        i = col_pos as isize;
                        Self::emit_data_callback(
                            &mut slf.marks.header_field,
                            &on_header_field,
                            py,
                            data_obj,
                            &boundary,
                            entry_flags,
                            i,
                            length,
                            false,
                        )?;
                        state = MP_HEADER_VALUE_START;
                    } else {
                        i = len_isize;
                    }
                }
                MP_HEADER_VALUE_START => {
                    if c == b' ' {
                        current_header_size += 1;
                        if current_header_size > max_header_size {
                            return Err(raise_parse_error(
                                py,
                                "MultipartParseError",
                                "Maximum header size exceeded",
                                Some(ui),
                            ));
                        }
                        i += 1;
                        continue;
                    }
                    slf.marks.header_value = Some(ui as isize);
                    state = MP_HEADER_VALUE;
                    i -= 1;
                }
                MP_HEADER_VALUE => {
                    let cr = find_byte(&bytes[ui..length], b'\r').map(|o| ui + o);
                    let end = cr.unwrap_or(length);
                    current_header_size += end - ui;
                    if current_header_size > max_header_size {
                        return Err(raise_parse_error(
                            py,
                            "MultipartParseError",
                            "Maximum header size exceeded",
                            Some(ui),
                        ));
                    }
                    // A lone LF would be read as a line break by some parsers and not by others.
                    if let Some(off) = find_byte(&bytes[ui..end], b'\n') {
                        let lf = ui + off;
                        return Err(raise_parse_error(
                            py,
                            "MultipartParseError",
                            &format!("Found bare LF in header value at {lf}"),
                            Some(lf),
                        ));
                    }
                    if let Some(cr_pos) = cr {
                        i = cr_pos as isize;
                        Self::emit_data_callback(
                            &mut slf.marks.header_value,
                            &on_header_value,
                            py,
                            data_obj,
                            &boundary,
                            entry_flags,
                            i,
                            length,
                            false,
                        )?;
                        call_event(&on_header_end, py)?;
                        current_header_size = 0;
                        if bytes[cr_pos..length].starts_with(b"\r\n") {
                            i += 1;
                            state = MP_HEADER_FIELD_START;
                        } else {
                            state = MP_HEADER_VALUE_ALMOST_DONE;
                        }
                    } else {
                        i = len_isize;
                    }
                }
                MP_HEADER_VALUE_ALMOST_DONE => {
                    if c != b'\n' {
                        return Err(raise_parse_error(
                            py,
                            "MultipartParseError",
                            &format!("Did not find LF character at end of header (found {c})"),
                            Some(ui),
                        ));
                    }
                    state = MP_HEADER_FIELD_START;
                }
                MP_HEADERS_ALMOST_DONE => {
                    if c != b'\n' {
                        return Err(raise_parse_error(
                            py,
                            "MultipartParseError",
                            &format!("Did not find LF at end of headers (found {c})"),
                            Some(ui),
                        ));
                    }
                    call_event(&on_headers_finished, py)?;
                    index = 2;
                    flags = 0;
                    state = MP_PART_DATA_START;
                }
                // RFC 2046 section 5.1.1: a part may have headers and no body, so the CRLF that
                // ended the headers can also begin the next delimiter. `index` starts at 2 to count
                // that CRLF, which is never part of the data.
                MP_PART_DATA_START => {
                    // Set when these bytes turn out to be data: what to replay from the delimiter.
                    let mut replay: Option<&[u8]> = None;
                    let mut replay_buf;
                    if index == 2 && c != b'-' {
                        replay = Some(&[]);
                    } else if index < boundary_length {
                        if boundary[index] == c {
                            index += 1;
                        } else {
                            replay = Some(&boundary[2..index]);
                        }
                    } else if index == boundary_length {
                        if c == b'\r' {
                            flags |= FLAG_PART_BOUNDARY;
                            index += 1;
                        } else if c == b'-' {
                            flags |= FLAG_LAST_BOUNDARY;
                            index += 1;
                        } else if c == b' ' || c == b'\t' {
                            index = 0;
                            state = MP_BOUNDARY_PADDING;
                        } else {
                            replay = Some(&boundary[2..]);
                        }
                    } else if flags & FLAG_PART_BOUNDARY != 0 && c == b'\n' {
                        flags = 0;
                        call_event(&on_part_end, py)?;
                        call_event(&on_part_begin, py)?;
                        current_header_count = 0;
                        current_header_size = 0;
                        index = 0;
                        state = MP_HEADER_FIELD_START;
                    } else if flags & FLAG_LAST_BOUNDARY != 0 && c == b'-' {
                        flags = 0;
                        call_event(&on_part_end, py)?;
                        call_event(&on_end, py)?;
                        state = MP_END;
                    } else {
                        replay_buf = boundary[2..].to_vec();
                        replay_buf.push(if flags & FLAG_PART_BOUNDARY != 0 {
                            b'\r'
                        } else {
                            b'-'
                        });
                        replay = Some(&replay_buf);
                    }

                    if let Some(seen) = replay {
                        if !seen.is_empty() {
                            let seen = PyBytes::new(py, seen);
                            call_data(&on_part_data, py, seen.as_any(), 0, seen.as_bytes().len())?;
                        }
                        flags = 0;
                        index = 0;
                        slf.marks.part_data = Some(i);
                        state = MP_PART_DATA;
                        continue; // Look at this byte again as part data.
                    }
                }
                MP_PART_DATA => {
                    let mut prev_index = index;
                    let mut cur_c = c;
                    if index == 0 {
                        if let Some(off) = find_subslice(&bytes[ui..length], &boundary) {
                            let i0 = ui + off;
                            let after = i0 + boundary_length;
                            if bytes[after..length].starts_with(b"\r\n") {
                                Self::emit_data_callback(
                                    &mut slf.marks.part_data,
                                    &on_part_data,
                                    py,
                                    data_obj,
                                    &boundary,
                                    entry_flags,
                                    i0 as isize,
                                    length,
                                    false,
                                )?;
                                call_event(&on_part_end, py)?;
                                call_event(&on_part_begin, py)?;
                                current_header_count = 0;
                                current_header_size = 0;
                                state = MP_HEADER_FIELD_START;
                                i = (after + 2) as isize;
                                continue;
                            }
                            index = boundary_length - 1;
                            let ni = i0 + boundary_length - 1;
                            i = ni as isize;
                            cur_c = bytes[ni];
                        } else {
                            let tail_start = ui.max(length.saturating_sub(boundary_length - 1));
                            if let Some(k_off) = rfind_byte(&bytes[tail_start..length], boundary[0])
                            {
                                let k = tail_start + k_off;
                                if boundary.starts_with(&bytes[k..length]) {
                                    index = length - k;
                                }
                            }
                            break;
                        }
                    }

                    if index < boundary_length {
                        if boundary[index] == cur_c {
                            index += 1;
                        } else {
                            index = 0;
                        }
                    } else if index == boundary_length {
                        index += 1;
                        if cur_c == b'\r' {
                            flags |= FLAG_PART_BOUNDARY;
                        } else if cur_c == b'-' {
                            flags |= FLAG_LAST_BOUNDARY;
                        } else if cur_c == b' ' || cur_c == b'\t' {
                            Self::emit_data_callback(
                                &mut slf.marks.part_data,
                                &on_part_data,
                                py,
                                data_obj,
                                &boundary,
                                entry_flags,
                                i - (boundary_length as isize),
                                length,
                                false,
                            )?;
                            slf.marks.part_data = None;
                            index = 0;
                            state = MP_BOUNDARY_PADDING;
                        } else {
                            index = 0;
                        }
                    } else if index == boundary_length + 1 {
                        if flags & FLAG_PART_BOUNDARY != 0 {
                            if cur_c == b'\n' {
                                flags &= !FLAG_PART_BOUNDARY;
                                Self::emit_data_callback(
                                    &mut slf.marks.part_data,
                                    &on_part_data,
                                    py,
                                    data_obj,
                                    &boundary,
                                    entry_flags,
                                    i - (index as isize),
                                    length,
                                    false,
                                )?;
                                call_event(&on_part_end, py)?;
                                call_event(&on_part_begin, py)?;
                                current_header_count = 0;
                                current_header_size = 0;
                                index = 0;
                                state = MP_HEADER_FIELD_START;
                                i += 1;
                                continue;
                            }
                            index = 0;
                            flags &= !FLAG_PART_BOUNDARY;
                        } else if flags & FLAG_LAST_BOUNDARY != 0 {
                            if cur_c == b'-' {
                                Self::emit_data_callback(
                                    &mut slf.marks.part_data,
                                    &on_part_data,
                                    py,
                                    data_obj,
                                    &boundary,
                                    entry_flags,
                                    i - (index as isize),
                                    length,
                                    false,
                                )?;
                                call_event(&on_part_end, py)?;
                                call_event(&on_end, py)?;
                                state = MP_END;
                            } else {
                                index = 0;
                            }
                        }
                    }

                    if index == 0 && prev_index > 0 {
                        prev_index = 0;
                        let _ = prev_index;
                        i -= 1;
                    }
                }
                MP_BOUNDARY_PADDING => {
                    if index == 0 && c == b'\r' {
                        index = 1;
                    } else if index == 1 && c == b'\n' {
                        call_event(&on_part_end, py)?;
                        call_event(&on_part_begin, py)?;
                        current_header_count = 0;
                        current_header_size = 0;
                        index = 0;
                        state = MP_HEADER_FIELD_START;
                    } else if index == 1 || (c != b' ' && c != b'\t') {
                        return Err(raise_parse_error(
                            py,
                            "MultipartParseError",
                            &format!("Did not find CRLF after boundary padding at {ui}"),
                            Some(ui),
                        ));
                    }
                }
                MP_END_BOUNDARY => {
                    if index == boundary_length - 1 {
                        if c != b'-' {
                            return Err(raise_parse_error(
                                py,
                                "MultipartParseError",
                                &format!("Did not find - at end of boundary ({ui})"),
                                Some(ui),
                            ));
                        }
                        index += 1;
                        call_event(&on_end, py)?;
                        state = MP_END;
                    }
                }
                MP_END => {
                    break;
                }
                _ => {
                    return Err(raise_parse_error(
                        py,
                        "MultipartParseError",
                        &format!("Reached an unknown state {state} at {ui}"),
                        Some(ui),
                    ));
                }
            }

            i += 1;
        }

        Self::emit_data_callback(
            &mut slf.marks.header_field,
            &on_header_field,
            py,
            data_obj,
            &boundary,
            entry_flags,
            len_isize,
            length,
            true,
        )?;
        Self::emit_data_callback(
            &mut slf.marks.header_value,
            &on_header_value,
            py,
            data_obj,
            &boundary,
            entry_flags,
            len_isize,
            length,
            true,
        )?;
        Self::emit_data_callback(
            &mut slf.marks.part_data,
            &on_part_data,
            py,
            data_obj,
            &boundary,
            entry_flags,
            (length - index) as isize,
            length,
            true,
        )?;

        slf.state = state;
        slf.index = index;
        slf.flags = flags;
        slf.current_header_count = current_header_count;
        slf.current_header_size = current_header_size;
        slf.current_size += length;

        Ok(length)
    }

    fn finalize(&self) {}

    fn __repr__(&self, py: Python<'_>) -> PyResult<String> {
        let b_repr = self.boundary.bind(py).repr()?;
        Ok(format!("MultipartParser(boundary={b_repr})"))
    }
}

#[pymodule(gil_used = false)]
fn _pmultipart(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(parse_options_header, m)?)?;
    m.add_function(wrap_pyfunction!(decode_base64_block, m)?)?;
    m.add_function(wrap_pyfunction!(decode_qp, m)?)?;
    m.add_class::<BaseParser>()?;
    m.add_class::<OctetStreamParser>()?;
    m.add_class::<QuerystringParser>()?;
    m.add_class::<MultipartParser>()?;
    Ok(())
}
