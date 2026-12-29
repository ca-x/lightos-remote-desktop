//! Upload each capture once, write directly into a registered NVENC resource.
//! PTX is bundled so the host only needs the NVIDIA driver.
use anyhow::{Context, Result};
use cudarc::{
    driver::{
        CudaContext, CudaFunction, CudaSlice, CudaStream, DevicePtr, LaunchConfig, PushKernelArg,
    },
    nvrtc::Ptx,
};
use kodecs_nvenc::{
    safe::{Bitstream, EncodePictureParams, RegisteredResource, Session},
    sys::nvEncodeAPI::NV_ENC_INPUT_RESOURCE_TYPE,
};
use std::sync::Arc;

pub(super) struct Scaler {
    stream: Arc<CudaStream>,
    kernel: CudaFunction,
    src: Option<CudaSlice<u8>>,
    dst: RegisteredResource<CudaSlice<u8>>,
    address: u64,
    pitch: u32,
    width: u32,
    height: u32,
    output: Option<Bitstream>,
}
impl Scaler {
    pub fn new(
        cuda: &Arc<CudaContext>,
        session: &Session,
        width: u32,
        height: u32,
    ) -> Result<Self> {
        let stream = cuda.default_stream();
        let kernel = cuda
            .load_module(Ptx::from_src(include_str!("resize.ptx")))?
            .load_function("resize")?;
        let pitch = (width * 4).next_multiple_of(256);
        let allocation = stream.alloc_zeros::<u8>((pitch * height) as usize)?;
        let address = allocation.device_ptr(&stream).0;
        stream.synchronize()?;
        // SAFETY: the marker owns the entire pitched ABGR allocation. All
        // writes are complete before mapping, and finish/unmap precede reuse.
        let dst = unsafe {
            session.register_generic_resource(
                allocation,
                NV_ENC_INPUT_RESOURCE_TYPE::NV_ENC_INPUT_RESOURCE_TYPE_CUDADEVICEPTR,
                address as *mut _,
                pitch,
                height,
            )?
        };
        Ok(Self {
            stream,
            kernel,
            src: None,
            dst,
            address,
            pitch,
            width,
            height,
            output: Some(session.create_output_bitstream()?),
        })
    }
    pub fn encode(
        &mut self,
        session: &mut Session,
        rgba: &[u8],
        (w, h): (u32, u32),
        params: EncodePictureParams,
    ) -> Result<Vec<u8>> {
        if self.src.as_ref().map(|b| b.len()) != Some(rgba.len()) {
            self.src = Some(self.stream.alloc_zeros(rgba.len())?);
        }
        let src = self.src.as_mut().unwrap();
        self.stream.memcpy_htod(rgba, src)?;
        let config = LaunchConfig {
            grid_dim: (self.width.div_ceil(16), self.height.div_ceil(16), 1),
            block_dim: (16, 16, 1),
            shared_mem_bytes: 0,
        };
        // SAFETY: encode_scaled checked source length and dimensions. The
        // kernel clips its final block and writes only width*4 bytes per row.
        unsafe {
            self.stream
                .launch_builder(&self.kernel)
                .arg(&*src)
                .arg(&self.address)
                .arg(&w)
                .arg(&h)
                .arg(&self.width)
                .arg(&self.height)
                .arg(&self.pitch)
                .launch(config)?;
        }
        self.stream.synchronize()?;
        let input = self.dst.map()?;
        let output = self.output.take().context("missing NVENC output")?;
        let frame = session
            .encode_picture(input, output, params)
            .map_err(|err| err.error)?
            .context("NVENC unexpectedly buffered scaled frame")?;
        let (data, _, input, output) = frame.finish()?;
        input.unmap()?;
        self.output = Some(output);
        Ok(data)
    }
}
