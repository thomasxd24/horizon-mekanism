// Mekanism's `core/sps.fsh`: the texture in the vertex's colour, added to the frame.
fn pipeline_fragment(input: PipelineInput) -> vec4<f32> {
    return pipeline_texture(input.uv) * input.color;
}
