/* mini_pdk.tf - a small Synopsys technology file for learning with sililand.
 *
 * MIT License, written for sililand. Layer names and GDS numbers follow the
 * open SkyWater SKY130 layer table, so the file opens
 * fixtures/layout/sample_chip.gds, alu_sky130.def / alu_sky130.lef and
 * fixtures/synopsys/alu_icc2.def. mini_pdk.map describes the same stack.
 *
 *   sililand layout fixtures/layout/sample_chip.gds --layer-map fixtures/synopsys/mini_pdk.tf
 *
 * What sililand reads:
 *
 *   Color <number> { name = "..." redIntensity = r greenIntensity = g blueIntensity = b }
 *       A Layer names a colour by number (color = 12 or color = "12") or by
 *       name (color = "blue"); both give the same RGB (0..255 each).
 *       A name with no Color block may be a basic colour ("gray") or
 *       "#RRGGBB"; any other name, or no color at all, gets a stable colour
 *       derived from the name.
 *
 *   Layer "<name>" { layerNumber = N dataType = D maskName = "..." color = ... }
 *       In this file layerNumber is the GDS stream layer number
 *       (layerNumber == stream) and dataType is the stream datatype; a
 *       dataType left out means 0. A layer without layerNumber (prBoundary
 *       below) is reached from DEF/LEF by name only and has no GDS pair.
 *       maskName becomes a second DEF/LEF name of the layer, unless it is
 *       some layer's own name or an earlier layer's maskName already.
 *       Layers stack in the order written, 10 apart; prBoundary sits at 0.
 *
 * Everything else - Technology, Tile, Stipple, ContactCode, DesignRule, and
 * the DRC values inside a Layer (pitch, minWidth, fatTbl*, ...) - is read past
 * and ignored. Statements may end in ";" or not.
 */

Technology {
    name                = "mini_pdk"
    unitLengthName      = "micron"
    lengthPrecision     = 1000
    gridResolution      = 5
}

// ---- Colours: numbered blocks, each with a name as well --------------------

Color 2 {
    name            = "green"
    rgbDefined      = 1
    redIntensity    = 70
    greenIntensity  = 200
    blueIntensity   = 90
}

Color 3 {
    name = "red" ; rgbDefined = 1 ;
    redIntensity = 230 ; greenIntensity = 70 ; blueIntensity = 70 ;
}

Color 12 {
    name            = "blue"
    rgbDefined      = 1
    redIntensity    = 78
    greenIntensity  = 168
    blueIntensity   = 222
}

Color 13 {
    name            = "yellow"
    rgbDefined      = 1
    redIntensity    = 255
    greenIntensity  = 212
    blueIntensity   = 59
}

Color 14 {
    name            = "salmon"
    rgbDefined      = 1
    redIntensity    = 255
    greenIntensity  = 107
    blueIntensity   = 107
}

Color 15 {
    name            = "lilac"
    rgbDefined      = 1
    redIntensity    = 180
    greenIntensity  = 130
    blueIntensity   = 230
}

Color 16 {
    name            = "amber"
    rgbDefined      = 1
    redIntensity    = 255
    greenIntensity  = 170
    blueIntensity   = 60
}

// ---- Display patterns and the placement site: skipped ----------------------

Stipple "dots" {
    width   = 4
    height  = 4
    pattern = (0, 0, 0, 0,
               0, 1, 0, 0,
               0, 0, 0, 0,
               0, 0, 0, 1)
}

Tile "unithd" {
    width   = 0.46
    height  = 2.72
}

// ---- Layers, bottom to top -------------------------------------------------

Layer "prBoundary" {
    // No layerNumber: DEF DIEAREA and LEF macro outlines draw here by name.
    color           = "gray"        // basic colour name, no Color block
}

Layer "diff" {
    layerNumber     = 65
    dataType        = 20
    maskName        = "active"
    color           = 2             // Color 2, by number
    minWidth        = 0.15
    minSpacing      = 0.27
}

Layer "poly" {
    layerNumber     = 66
    dataType        = 20
    maskName        = "poly"        // its own name: nothing to add
    color           = "3"           // Color 3, by number in quotes
    minWidth        = 0.15
    minSpacing      = 0.21
}

Layer "li1" {
    layerNumber     = 67
    dataType        = 20
    maskName        = "li"
    color           = "lilac"       // Color 15, by name
    pitch           = 0.46
    minWidth        = 0.17
    minSpacing      = 0.17
}

Layer "met1" {
    layerNumber     = 68
    dataType        = 20
    maskName        = "metal1"
    color           = "blue"        // Color 12, by name
    pitch           = 0.34
    defaultWidth    = 0.14
    minWidth        = 0.14
    minSpacing      = 0.14
    fatTblDimension = 3
    fatTblThreshold = (0, 1.5, 3.0)
    fatTblSpacing   = (0.14, 0.28, 0.28,
                       0.28, 0.28, 0.28,
                       0.28, 0.28, 0.28)
}

Layer "via" {
    layerNumber     = 68
    dataType        = 44
    maskName        = "via1"
    color           = 13
    cutWidth        = 0.15
    minSpacing      = 0.17
}

Layer "met2" {
    layerNumber     = 69
    dataType        = 20
    maskName        = "metal2"
    color           = 14
    pitch           = 0.46
    defaultWidth    = 0.14
    minWidth        = 0.14
    minSpacing      = 0.14
}

Layer "via2" {
    layerNumber     = 69
    dataType        = 44
    maskName        = "via2"        // its own name: nothing to add
    color           = "amber"
    cutWidth        = 0.2
    minSpacing      = 0.2
}

Layer "met3" {
    layerNumber     = 70
    dataType        = 20
    maskName        = "metal3"
    color           = "#51CF66"     // hex, no Color block
    pitch           = 0.68
    minWidth        = 0.3
    minSpacing      = 0.3
}

Layer "via3" {
    layerNumber     = 70
    dataType        = 44
    maskName        = "via3"
    // No color: a stable colour derived from the name.
    cutWidth        = 0.2
    minSpacing      = 0.2
}

Layer "met4" {
    layerNumber     = 71
    dataType        = 20
    maskName        = "metal4"
    color           = "#C878FF"
    pitch           = 0.92
    minWidth        = 0.3
    minSpacing      = 0.3
}

// ---- Via definitions and spacing rules: skipped ----------------------------

ContactCode "via12_1cut" {
    contactCodeNumber   = 1
    cutLayer            = "via"
    lowerLayer          = "met1"
    upperLayer          = "met2"
    cutWidth            = 0.15
    cutHeight           = 0.15
    upperLayerEncWidth  = 0.055
    upperLayerEncHeight = 0.085
    lowerLayerEncWidth  = 0.055
    lowerLayerEncHeight = 0.085
}

DesignRule {
    layer1      = "via"
    layer2      = "via2"
    minSpacing  = 0
}
