//! Finds the optional Ruff and ty executables and runs them. Doctor never installs a tool: an
//! executable that is not in the project's venv or on `PATH` leaves its advice unverified.
//!
//! Also holds the read-only packaging probes: the PEP 639 SPDX expression validator, Docker's
//! ordered `.dockerignore` evaluator, and the `src/` Python module layout check.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::spec::Tool;
use crate::venv::Venv;

/// An executable of Ruff or ty located on disk.
#[derive(Debug, Clone)]
pub(crate) struct Installed {
    pub(crate) path: PathBuf,
}

/// One optional checker, found or not.
#[derive(Debug, Clone)]
pub(crate) struct Checker {
    pub(crate) installed: Option<Installed>,
    pub(crate) probe_error: Option<String>,
}

impl Checker {
    /// The checker in the venv of `root`, or else on `PATH`.
    pub(crate) fn find(tool: Tool, root: &Path) -> Self {
        let Some(path) = executable(tool.name(), root) else {
            return Self {
                installed: None,
                probe_error: None,
            };
        };
        let (installed, probe_error) = match Command::new(&path).arg("--version").output() {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout);
                if text.split_whitespace().nth(1).is_some() {
                    (Some(Installed { path }), None)
                } else {
                    (
                        None,
                        Some(format!(
                            "{} --version produced unrecognized output: {}",
                            path.display(),
                            text.trim()
                        )),
                    )
                }
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stderr = stderr.trim();
                let detail = if stderr.is_empty() {
                    format!("exited with {}", output.status)
                } else {
                    format!("exited with {}: {stderr}", output.status)
                };
                (
                    None,
                    Some(format!("{} --version failed ({detail})", path.display())),
                )
            }
            Err(error) => (
                None,
                Some(format!("{} --version failed: {error}", path.display())),
            ),
        };
        Self {
            installed,
            probe_error,
        }
    }
}

/// The executable `name` in the project's venv, or else the first on `PATH`.
fn executable(name: &str, root: &Path) -> Option<PathBuf> {
    let names = [name.to_owned(), format!("{name}.exe")];
    let venv = Venv::find_from(root).map(|venv| {
        let root = venv.root().to_path_buf();
        vec![root.join("bin"), root.join("Scripts")]
    });
    let path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    venv.into_iter()
        .flatten()
        .chain(path)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}

/// Why `expression` is not a valid PEP 639 SPDX license expression, or `None` when it is valid.
///
/// Grammar: `expr := and ("OR" and)*`, `and := term ("AND" term)*`,
/// `term := "(" expr ")" | license ["WITH" exception]`, where `license` is an SPDX license list
/// identifier (optionally suffixed `+`), `LicenseRef-<id>`, or `DocumentRef-<id>:LicenseRef-<id>`.
/// Operators match case-insensitively; license, exception, and `LicenseRef-` identifiers must use
/// their exact SPDX case and deprecated identifiers are rejected, matching what `uv build` accepts.
pub(crate) fn spdx_expression_defect(expression: &str) -> Option<String> {
    let tokens = spdx_tokens(expression);
    if tokens.is_empty() {
        return Some("license expression is empty or whitespace".to_owned());
    }
    let mut parser = SpdxParser { tokens, pos: 0 };
    if let Err(defect) = parser.expression() {
        return Some(defect);
    }
    parser
        .tokens
        .get(parser.pos)
        .map(|token| format!("unexpected `{}` after a complete expression", token.text()))
}

/// One lexical token of an SPDX license expression.
#[derive(Debug, Clone, Copy)]
enum SpdxToken<'a> {
    Open,
    Close,
    Word(&'a str),
}

impl SpdxToken<'_> {
    const fn text(&self) -> &str {
        match self {
            Self::Open => "(",
            Self::Close => ")",
            Self::Word(word) => word,
        }
    }
}

fn spdx_tokens(expression: &str) -> Vec<SpdxToken<'_>> {
    let mut tokens = Vec::new();
    let mut start: Option<usize> = None;
    for (index, ch) in expression.char_indices() {
        if ch.is_whitespace() || ch == '(' || ch == ')' {
            if let Some(begin) = start.take() {
                tokens.push(SpdxToken::Word(&expression[begin..index]));
            }
            match ch {
                '(' => tokens.push(SpdxToken::Open),
                ')' => tokens.push(SpdxToken::Close),
                _ => {}
            }
        } else if start.is_none() {
            start = Some(index);
        }
    }
    if let Some(begin) = start {
        tokens.push(SpdxToken::Word(&expression[begin..]));
    }
    tokens
}

/// Recursive-descent parser over [`SpdxToken`]s.
struct SpdxParser<'a> {
    tokens: Vec<SpdxToken<'a>>,
    pos: usize,
}

impl SpdxParser<'_> {
    fn eat_operator(&mut self, operator: &str) -> bool {
        let matched = matches!(
            self.tokens.get(self.pos),
            Some(SpdxToken::Word(word)) if word.eq_ignore_ascii_case(operator)
        );
        if matched {
            self.pos += 1;
        }
        matched
    }

    fn next(&mut self) -> Option<SpdxToken<'_>> {
        let token = self.tokens.get(self.pos).copied();
        self.pos += 1;
        token
    }

    fn expression(&mut self) -> Result<(), String> {
        self.conjunction()?;
        while self.eat_operator("OR") {
            self.conjunction()?;
        }
        Ok(())
    }

    fn conjunction(&mut self) -> Result<(), String> {
        self.term()?;
        while self.eat_operator("AND") {
            self.term()?;
        }
        Ok(())
    }

    fn term(&mut self) -> Result<(), String> {
        match self.next() {
            Some(SpdxToken::Open) => {
                self.expression()?;
                match self.next() {
                    Some(SpdxToken::Close) => Ok(()),
                    _ => Err("unbalanced `(` in license expression".to_owned()),
                }
            }
            Some(SpdxToken::Close) => Err("unexpected `)` in license expression".to_owned()),
            Some(SpdxToken::Word(word)) if is_spdx_operator(word) => Err(format!(
                "operator `{word}` appears where a license identifier is expected"
            )),
            Some(SpdxToken::Word(word)) => {
                spdx_license_defect(word)?;
                if self.eat_operator("WITH") {
                    match self.next() {
                        Some(SpdxToken::Word(exception)) if is_spdx_exception(exception) => Ok(()),
                        Some(token) => Err(format!(
                            "`{}` is not an SPDX license exception identifier",
                            token.text()
                        )),
                        None => Err("`WITH` lacks a license exception".to_owned()),
                    }
                } else {
                    Ok(())
                }
            }
            None => Err("license expression ends where a license identifier is expected (dangling operator)".to_owned()),
        }
    }
}

fn is_spdx_operator(word: &str) -> bool {
    ["AND", "OR", "WITH"]
        .iter()
        .any(|operator| word.eq_ignore_ascii_case(operator))
}

fn is_spdx_idstring(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '.' || ch == '-')
}

fn spdx_license_defect(word: &str) -> Result<(), String> {
    if let Some(rest) = word.strip_prefix("LicenseRef-") {
        return if is_spdx_idstring(rest) {
            Ok(())
        } else {
            Err(format!(
                "`{word}` is not a well-formed `LicenseRef-` identifier"
            ))
        };
    }
    if let Some(rest) = word.strip_prefix("DocumentRef-") {
        let valid = rest.split_once(':').is_some_and(|(document, license)| {
            is_spdx_idstring(document)
                && license
                    .strip_prefix("LicenseRef-")
                    .is_some_and(is_spdx_idstring)
        });
        return if valid {
            Ok(())
        } else {
            Err(format!(
                "`{word}` is not a well-formed `DocumentRef-` identifier"
            ))
        };
    }
    let id = word.strip_suffix('+').unwrap_or(word);
    if SPDX_LICENSE_IDS
        .split_ascii_whitespace()
        .any(|known| known == id)
    {
        Ok(())
    } else {
        Err(format!(
            "`{word}` is not a current SPDX license identifier (exact case, not deprecated)"
        ))
    }
}

fn is_spdx_exception(word: &str) -> bool {
    SPDX_EXCEPTION_IDS
        .split_ascii_whitespace()
        .any(|known| known == word)
}

/// Non-deprecated SPDX license list 3.27.0 identifiers (`PyPA` `packaging` 26.3 `_spdx.LICENSES`), space-separated.
const SPDX_LICENSE_IDS: &str = "0BSD 3D-Slicer-1.0 AAL Abstyles AdaCore-doc Adobe-2006 Adobe-Display-PostScript \
    Adobe-Glyph Adobe-Utopia ADSL AFL-1.1 AFL-1.2 AFL-2.0 AFL-2.1 AFL-3.0 Afmparse \
    AGPL-1.0-only AGPL-1.0-or-later AGPL-3.0-only AGPL-3.0-or-later Aladdin AMD-newlib \
    AMDPLPA AML AML-glslang AMPAS ANTLR-PD ANTLR-PD-fallback any-OSI any-OSI-perl-modules \
    Apache-1.0 Apache-1.1 Apache-2.0 APAFML APL-1.0 App-s2p APSL-1.0 APSL-1.1 APSL-1.2 \
    APSL-2.0 Arphic-1999 Artistic-1.0 Artistic-1.0-cl8 Artistic-1.0-Perl Artistic-2.0 \
    Artistic-dist Aspell-RU ASWF-Digital-Assets-1.0 ASWF-Digital-Assets-1.1 Baekmuk Bahyph \
    Barr bcrypt-Solar-Designer Beerware Bitstream-Charter Bitstream-Vera BitTorrent-1.0 \
    BitTorrent-1.1 blessing BlueOak-1.0.0 Boehm-GC Boehm-GC-without-fee Borceux \
    Brian-Gladman-2-Clause Brian-Gladman-3-Clause BSD-1-Clause BSD-2-Clause \
    BSD-2-Clause-Darwin BSD-2-Clause-first-lines BSD-2-Clause-Patent \
    BSD-2-Clause-pkgconf-disclaimer BSD-2-Clause-Views BSD-3-Clause BSD-3-Clause-acpica \
    BSD-3-Clause-Attribution BSD-3-Clause-Clear BSD-3-Clause-flex BSD-3-Clause-HP \
    BSD-3-Clause-LBNL BSD-3-Clause-Modification BSD-3-Clause-No-Military-License \
    BSD-3-Clause-No-Nuclear-License BSD-3-Clause-No-Nuclear-License-2014 \
    BSD-3-Clause-No-Nuclear-Warranty BSD-3-Clause-Open-MPI BSD-3-Clause-Sun BSD-4-Clause \
    BSD-4-Clause-Shortened BSD-4-Clause-UC BSD-4.3RENO BSD-4.3TAHOE \
    BSD-Advertising-Acknowledgement BSD-Attribution-HPND-disclaimer BSD-Inferno-Nettverk \
    BSD-Protection BSD-Source-beginning-file BSD-Source-Code BSD-Systemics \
    BSD-Systemics-W3Works BSL-1.0 BUSL-1.1 bzip2-1.0.6 C-UDA-1.0 CAL-1.0 \
    CAL-1.0-Combined-Work-Exception Caldera Caldera-no-preamble Catharon CATOSL-1.1 \
    CC-BY-1.0 CC-BY-2.0 CC-BY-2.5 CC-BY-2.5-AU CC-BY-3.0 CC-BY-3.0-AT CC-BY-3.0-AU \
    CC-BY-3.0-DE CC-BY-3.0-IGO CC-BY-3.0-NL CC-BY-3.0-US CC-BY-4.0 CC-BY-NC-1.0 \
    CC-BY-NC-2.0 CC-BY-NC-2.5 CC-BY-NC-3.0 CC-BY-NC-3.0-DE CC-BY-NC-4.0 CC-BY-NC-ND-1.0 \
    CC-BY-NC-ND-2.0 CC-BY-NC-ND-2.5 CC-BY-NC-ND-3.0 CC-BY-NC-ND-3.0-DE CC-BY-NC-ND-3.0-IGO \
    CC-BY-NC-ND-4.0 CC-BY-NC-SA-1.0 CC-BY-NC-SA-2.0 CC-BY-NC-SA-2.0-DE CC-BY-NC-SA-2.0-FR \
    CC-BY-NC-SA-2.0-UK CC-BY-NC-SA-2.5 CC-BY-NC-SA-3.0 CC-BY-NC-SA-3.0-DE \
    CC-BY-NC-SA-3.0-IGO CC-BY-NC-SA-4.0 CC-BY-ND-1.0 CC-BY-ND-2.0 CC-BY-ND-2.5 CC-BY-ND-3.0 \
    CC-BY-ND-3.0-DE CC-BY-ND-4.0 CC-BY-SA-1.0 CC-BY-SA-2.0 CC-BY-SA-2.0-UK CC-BY-SA-2.1-JP \
    CC-BY-SA-2.5 CC-BY-SA-3.0 CC-BY-SA-3.0-AT CC-BY-SA-3.0-DE CC-BY-SA-3.0-IGO CC-BY-SA-4.0 \
    CC-PDDC CC-PDM-1.0 CC-SA-1.0 CC0-1.0 CDDL-1.0 CDDL-1.1 CDL-1.0 CDLA-Permissive-1.0 \
    CDLA-Permissive-2.0 CDLA-Sharing-1.0 CECILL-1.0 CECILL-1.1 CECILL-2.0 CECILL-2.1 \
    CECILL-B CECILL-C CERN-OHL-1.1 CERN-OHL-1.2 CERN-OHL-P-2.0 CERN-OHL-S-2.0 \
    CERN-OHL-W-2.0 CFITSIO check-cvs checkmk ClArtistic Clips CMU-Mach CMU-Mach-nodoc \
    CNRI-Jython CNRI-Python CNRI-Python-GPL-Compatible COIL-1.0 Community-Spec-1.0 \
    Condor-1.1 copyleft-next-0.3.0 copyleft-next-0.3.1 Cornell-Lossless-JPEG CPAL-1.0 \
    CPL-1.0 CPOL-1.02 Cronyx Crossword CryptoSwift CrystalStacker CUA-OPL-1.0 Cube curl \
    cve-tou D-FSL-1.0 DEC-3-Clause diffmark DL-DE-BY-2.0 DL-DE-ZERO-2.0 DOC DocBook-DTD \
    DocBook-Schema DocBook-Stylesheet DocBook-XML Dotseqn DRL-1.0 DRL-1.1 DSDP dtoa dvipdfm \
    ECL-1.0 ECL-2.0 EFL-1.0 EFL-2.0 eGenix Elastic-2.0 Entessa EPICS EPL-1.0 EPL-2.0 \
    ErlPL-1.1 etalab-2.0 EUDatagrid EUPL-1.0 EUPL-1.1 EUPL-1.2 Eurosym Fair FBM FDK-AAC \
    Ferguson-Twofish Frameworx-1.0 FreeBSD-DOC FreeImage FSFAP FSFAP-no-warranty-disclaimer \
    FSFUL FSFULLR FSFULLRSD FSFULLRWD FSL-1.1-ALv2 FSL-1.1-MIT FTL Furuseth fwlw \
    Game-Programming-Gems GCR-docs GD generic-xts GFDL-1.1-invariants-only \
    GFDL-1.1-invariants-or-later GFDL-1.1-no-invariants-only \
    GFDL-1.1-no-invariants-or-later GFDL-1.1-only GFDL-1.1-or-later \
    GFDL-1.2-invariants-only GFDL-1.2-invariants-or-later GFDL-1.2-no-invariants-only \
    GFDL-1.2-no-invariants-or-later GFDL-1.2-only GFDL-1.2-or-later \
    GFDL-1.3-invariants-only GFDL-1.3-invariants-or-later GFDL-1.3-no-invariants-only \
    GFDL-1.3-no-invariants-or-later GFDL-1.3-only GFDL-1.3-or-later Giftware GL2PS Glide \
    Glulxe GLWTPL gnuplot GPL-1.0-only GPL-1.0-or-later GPL-2.0-only GPL-2.0-or-later \
    GPL-3.0-only GPL-3.0-or-later Graphics-Gems gSOAP-1.3b gtkbook Gutmann HaskellReport \
    HDF5 hdparm HIDAPI Hippocratic-2.1 HP-1986 HP-1989 HPND HPND-DEC HPND-doc HPND-doc-sell \
    HPND-export-US HPND-export-US-acknowledgement HPND-export-US-modify HPND-export2-US \
    HPND-Fenneberg-Livingston HPND-INRIA-IMAG HPND-Intel HPND-Kevlin-Henney \
    HPND-Markus-Kuhn HPND-merchantability-variant HPND-MIT-disclaimer HPND-Netrek \
    HPND-Pbmplus HPND-sell-MIT-disclaimer-xserver HPND-sell-regexpr HPND-sell-variant \
    HPND-sell-variant-MIT-disclaimer HPND-sell-variant-MIT-disclaimer-rev HPND-UC \
    HPND-UC-export-US HTMLTIDY IBM-pibs ICU IEC-Code-Components-EULA IJG IJG-short \
    ImageMagick iMatix Imlib2 Info-ZIP Inner-Net-2.0 InnoSetup Intel Intel-ACPI \
    Interbase-1.0 IPA IPL-1.0 ISC ISC-Veillard Jam JasPer-2.0 jove JPL-image JPNIC JSON \
    Kastrup Kazlib Knuth-CTAN LAL-1.2 LAL-1.3 Latex2e Latex2e-translated-notice Leptonica \
    LGPL-2.0-only LGPL-2.0-or-later LGPL-2.1-only LGPL-2.1-or-later LGPL-3.0-only \
    LGPL-3.0-or-later LGPLLR Libpng libpng-1.6.35 libpng-2.0 libselinux-1.0 libtiff \
    libutil-David-Nugent LiLiQ-P-1.1 LiLiQ-R-1.1 LiLiQ-Rplus-1.1 Linux-man-pages-1-para \
    Linux-man-pages-copyleft Linux-man-pages-copyleft-2-para Linux-man-pages-copyleft-var \
    Linux-OpenIB LOOP LPD-document LPL-1.0 LPL-1.02 LPPL-1.0 LPPL-1.1 LPPL-1.2 LPPL-1.3a \
    LPPL-1.3c lsof Lucida-Bitmap-Fonts LZMA-SDK-9.11-to-9.20 LZMA-SDK-9.22 \
    Mackerras-3-Clause Mackerras-3-Clause-acknowledgment magaz mailprio MakeIndex man2html \
    Martin-Birgmeier McPhee-slideshow metamail Minpack MIPS MirOS MIT MIT-0 MIT-advertising \
    MIT-Click MIT-CMU MIT-enna MIT-feh MIT-Festival MIT-Khronos-old MIT-Modern-Variant \
    MIT-open-group MIT-testregex MIT-Wu MITNFA MMIXware Motosoto MPEG-SSG mpi-permissive \
    mpich2 MPL-1.0 MPL-1.1 MPL-2.0 MPL-2.0-no-copyleft-exception mplus MS-LPL MS-PL MS-RL \
    MTLL MulanPSL-1.0 MulanPSL-2.0 Multics Mup NAIST-2003 NASA-1.3 Naumen NBPL-1.0 NCBI-PD \
    NCGL-UK-2.0 NCL NCSA NetCDF Newsletr NGPL ngrep NICTA-1.0 NIST-PD NIST-PD-fallback \
    NIST-Software NLOD-1.0 NLOD-2.0 NLPL Nokia NOSL Noweb NPL-1.0 NPL-1.1 NPOSL-3.0 NRL \
    NTIA-PD NTP NTP-0 O-UDA-1.0 OAR OCCT-PL OCLC-2.0 ODbL-1.0 ODC-By-1.0 OFFIS OFL-1.0 \
    OFL-1.0-no-RFN OFL-1.0-RFN OFL-1.1 OFL-1.1-no-RFN OFL-1.1-RFN OGC-1.0 OGDL-Taiwan-1.0 \
    OGL-Canada-2.0 OGL-UK-1.0 OGL-UK-2.0 OGL-UK-3.0 OGTSL OLDAP-1.1 OLDAP-1.2 OLDAP-1.3 \
    OLDAP-1.4 OLDAP-2.0 OLDAP-2.0.1 OLDAP-2.1 OLDAP-2.2 OLDAP-2.2.1 OLDAP-2.2.2 OLDAP-2.3 \
    OLDAP-2.4 OLDAP-2.5 OLDAP-2.6 OLDAP-2.7 OLDAP-2.8 OLFL-1.3 OML OpenPBS-2.3 OpenSSL \
    OpenSSL-standalone OpenVision OPL-1.0 OPL-UK-3.0 OPUBL-1.0 OSET-PL-2.1 OSL-1.0 OSL-1.1 \
    OSL-2.0 OSL-2.1 OSL-3.0 PADL Parity-6.0.0 Parity-7.0.0 PDDL-1.0 PHP-3.0 PHP-3.01 Pixar \
    pkgconf Plexus pnmstitch PolyForm-Noncommercial-1.0.0 PolyForm-Small-Business-1.0.0 \
    PostgreSQL PPL PSF-2.0 psfrag psutils Python-2.0 Python-2.0.1 python-ldap Qhull QPL-1.0 \
    QPL-1.0-INRIA-2004 radvd Rdisc RHeCos-1.1 RPL-1.1 RPL-1.5 RPSL-1.0 RSA-MD RSCPL Ruby \
    Ruby-pty SAX-PD SAX-PD-2.0 Saxpath SCEA SchemeReport Sendmail Sendmail-8.23 \
    Sendmail-Open-Source-1.1 SGI-B-1.0 SGI-B-1.1 SGI-B-2.0 SGI-OpenGL SGP4 SHL-0.5 SHL-0.51 \
    SimPL-2.0 SISSL SISSL-1.2 SL Sleepycat SMAIL-GPL SMLNJ SMPPL SNIA snprintf SOFA \
    softSurfer Soundex Spencer-86 Spencer-94 Spencer-99 SPL-1.0 ssh-keyscan SSH-OpenSSH \
    SSH-short SSLeay-standalone SSPL-1.0 SugarCRM-1.1.3 SUL-1.0 Sun-PPP Sun-PPP-2000 SunPro \
    SWL swrule Symlinks TAPR-OHL-1.0 TCL TCP-wrappers TermReadKey TGPPL-1.0 ThirdEye \
    threeparttable TMate TORQUE-1.1 TOSL TPDL TPL-1.0 TrustedQSL TTWL TTYP0 TU-Berlin-1.0 \
    TU-Berlin-2.0 Ubuntu-font-1.0 UCAR UCL-1.0 ulem UMich-Merit Unicode-3.0 \
    Unicode-DFS-2015 Unicode-DFS-2016 Unicode-TOU UnixCrypt Unlicense Unlicense-libtelnet \
    Unlicense-libwhirlpool UPL-1.0 URT-RLE Vim VOSTROM VSL-1.0 W3C W3C-19980720 \
    W3C-20150513 w3m Watcom-1.0 Widget-Workshop Wsuipa WTFPL wwl X11 \
    X11-distribute-modifications-variant X11-swapped Xdebug-1.03 Xerox Xfig XFree86-1.1 \
    xinetd xkeyboard-config-Zinoviev xlock Xnet xpp XSkat xzoom YPL-1.0 YPL-1.1 Zed Zeeff \
    Zend-2.0 Zimbra-1.3 Zimbra-1.4 Zlib zlib-acknowledgement ZPL-1.1 ZPL-2.0 ZPL-2.1";

/// Non-deprecated SPDX license list 3.27.0 exception identifiers (`PyPA` `packaging` 26.3 `_spdx.EXCEPTIONS`), space-separated.
const SPDX_EXCEPTION_IDS: &str = "389-exception Asterisk-exception Asterisk-linking-protocols-exception \
    Autoconf-exception-2.0 Autoconf-exception-3.0 Autoconf-exception-generic \
    Autoconf-exception-generic-3.0 Autoconf-exception-macro Bison-exception-1.24 \
    Bison-exception-2.2 Bootloader-exception CGAL-linking-exception Classpath-exception-2.0 \
    CLISP-exception-2.0 cryptsetup-OpenSSL-exception Digia-Qt-LGPL-exception-1.1 \
    DigiRule-FOSS-exception eCos-exception-2.0 erlang-otp-linking-exception \
    Fawkes-Runtime-exception FLTK-exception fmt-exception Font-exception-2.0 \
    freertos-exception-2.0 GCC-exception-2.0 GCC-exception-2.0-note GCC-exception-3.1 \
    Gmsh-exception GNAT-exception GNOME-examples-exception GNU-compiler-exception \
    gnu-javamail-exception GPL-3.0-389-ds-base-exception GPL-3.0-interface-exception \
    GPL-3.0-linking-exception GPL-3.0-linking-source-exception GPL-CC-1.0 \
    GStreamer-exception-2005 GStreamer-exception-2008 harbour-exception \
    i2p-gpl-java-exception Independent-modules-exception KiCad-libraries-exception \
    LGPL-3.0-linking-exception libpri-OpenH323-exception Libtool-exception \
    Linux-syscall-note LLGPL LLVM-exception LZMA-exception mif-exception mxml-exception \
    OCaml-LGPL-linking-exception OCCT-exception-1.0 OpenJDK-assembly-exception-1.0 \
    openvpn-openssl-exception PCRE2-exception polyparse-exception \
    PS-or-PDF-font-exception-20170817 QPL-1.0-INRIA-2004-exception Qt-GPL-exception-1.0 \
    Qt-LGPL-exception-1.1 Qwt-exception-1.0 romic-exception RRDtool-FLOSS-exception-2.0 \
    SANE-exception SHL-2.0 SHL-2.1 stunnel-exception SWI-exception Swift-exception \
    Texinfo-exception u-boot-exception-2.0 UBDL-exception Universal-FOSS-exception-1.0 \
    vsftpd-openssl-exception WxWindows-exception-3.1 x11vnc-openssl-exception";

/// One parsed `.dockerignore` rule.
#[derive(Debug, Clone)]
struct DockerignoreRule {
    pattern: Vec<char>,
    exclusion: bool,
}

/// Parses `.dockerignore` text the way Docker does: `#` comment lines, trimmed blank lines,
/// `!` negation, lexical path cleaning, and leading `/` removal.
fn dockerignore_rules(text: &str) -> Vec<DockerignoreRule> {
    let mut rules = Vec::new();
    for raw in text.lines() {
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        if raw.starts_with('#') {
            continue;
        }
        let mut pattern = raw.trim();
        if pattern.is_empty() {
            continue;
        }
        let exclusion = pattern.starts_with('!');
        if exclusion {
            pattern = pattern[1..].trim();
        }
        let cleaned = clean_slash_path(pattern);
        let cleaned = if cleaned.len() > 1 {
            cleaned.strip_prefix('/').unwrap_or(&cleaned).to_owned()
        } else {
            cleaned
        };
        rules.push(DockerignoreRule {
            pattern: cleaned.chars().collect(),
            exclusion,
        });
    }
    rules
}

/// Lexical path cleaning equivalent to Go's `filepath.Clean` on slash-separated paths.
fn clean_slash_path(path: &str) -> String {
    if path.is_empty() {
        return String::new();
    }
    let rooted = path.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if parts.last().is_some_and(|last| *last != "..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    match (rooted, joined.is_empty()) {
        (true, _) => format!("/{joined}"),
        (false, true) => ".".to_owned(),
        (false, false) => joined,
    }
}

/// Whether Docker's ordered `.dockerignore` `rules` admit the slash-separated context `path`.
///
/// Mirrors `moby/patternmatcher` `MatchesOrParentMatches`: each rule is tested against the path and
/// every parent directory, and the last matching rule wins, so `!` negations re-admit paths.
pub(crate) fn dockerignore_admits(rules: &str, path: &str) -> bool {
    let rules = dockerignore_rules(rules);
    let file: Vec<char> = path.chars().collect();
    let parents: Vec<&str> = path.split('/').collect();
    let parents = &parents[..parents.len().saturating_sub(1)];
    let mut excluded = false;
    for rule in &rules {
        if rule.exclusion != excluded {
            continue;
        }
        let mut matched = glob_matches(&rule.pattern, &file);
        if !matched {
            matched = (1..=parents.len()).any(|depth| {
                let prefix: Vec<char> = parents[..depth].join("/").chars().collect();
                glob_matches(&rule.pattern, &prefix)
            });
        }
        if matched {
            excluded = !rule.exclusion;
        }
    }
    !excluded
}

/// Docker pattern match: `**` crosses separators, `*` and `?` stay within one segment,
/// `[...]` classes support `!`/`^` negation and ranges, and a backslash escapes the next character.
fn glob_matches(pattern: &[char], text: &[char]) -> bool {
    let Some((&head, rest)) = pattern.split_first() else {
        return text.is_empty();
    };
    match head {
        '*' if rest.first() == Some(&'*') => {
            let after = &rest[1..];
            if after.first() == Some(&'/') {
                let tail = &after[1..];
                glob_matches(tail, text)
                    || (1..=text.len())
                        .any(|cut| text[cut - 1] == '/' && glob_matches(tail, &text[cut..]))
            } else {
                (0..=text.len()).any(|cut| glob_matches(after, &text[cut..]))
            }
        }
        '*' => (0..=text.len())
            .take_while(|&cut| cut == 0 || text[cut - 1] != '/')
            .any(|cut| glob_matches(rest, &text[cut..])),
        '?' => text
            .split_first()
            .is_some_and(|(&ch, tail)| ch != '/' && glob_matches(rest, tail)),
        '[' => match_char_class(rest, text),
        '\\' => rest.split_first().is_some_and(|(&literal, after)| {
            text.split_first()
                .is_some_and(|(&ch, tail)| ch == literal && glob_matches(after, tail))
        }),
        literal => text
            .split_first()
            .is_some_and(|(&ch, tail)| ch == literal && glob_matches(rest, tail)),
    }
}

fn match_char_class(class_and_rest: &[char], text: &[char]) -> bool {
    let Some((&ch, tail)) = text.split_first() else {
        return false;
    };
    let Some(close) = class_and_rest.iter().skip(1).position(|&c| c == ']') else {
        return false;
    };
    let close = close + 1;
    let (negated, body) = match class_and_rest.first() {
        Some('!' | '^') => (true, &class_and_rest[1..close]),
        _ => (false, &class_and_rest[..close]),
    };
    let mut hit = false;
    let mut index = 0;
    while index < body.len() {
        if index + 2 < body.len() && body[index + 1] == '-' {
            hit |= body[index] <= ch && ch <= body[index + 2];
            index += 3;
        } else {
            hit |= body[index] == ch;
            index += 1;
        }
    }
    hit != negated && glob_matches(&class_and_rest[close + 1..], tail)
}

/// Whether `dir` holds a Python module (`*.py`/`*.pyi`) or a package with `__init__.py`/`__init__.pyi`.
pub(crate) fn has_python_module(dir: &Path) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            path.join("__init__.py").is_file() || path.join("__init__.pyi").is_file()
        } else {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext == "py" || ext == "pyi")
        }
    })
}
