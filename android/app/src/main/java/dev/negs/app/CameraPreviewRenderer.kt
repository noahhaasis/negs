package dev.negs.app

import android.graphics.SurfaceTexture
import android.opengl.GLES11Ext
import android.opengl.GLES30
import android.opengl.GLSurfaceView
import android.opengl.Matrix
import android.util.Log
import android.view.Surface
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.nio.FloatBuffer
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import javax.microedition.khronos.egl.EGLConfig
import javax.microedition.khronos.opengles.GL10

/**
 * Zero-copy OpenGL ES 3.0 viewfinder renderer: binds Camera2's preview stream directly
 * to a `GL_TEXTURE_EXTERNAL_OES` `SurfaceTexture` and applies the film's 3D `.cube` LUT
 * on the GPU at viewfinder frame rate.
 */
class CameraPreviewRenderer(
    private val requestRender: () -> Unit,
    private val displayRotationProvider: () -> Int,
    private val onSurfaceReady: (Surface, SurfaceTexture) -> Unit,
    private val onFirstFrameAfterSwitch: () -> Unit = {},
) : GLSurfaceView.Renderer {

    private var program = 0
    private var oesTextureId = 0
    private var lutTextureId = 0
    private var surfaceTexture: SurfaceTexture? = null
    private var previewSurface: Surface? = null

    private var posAttr = -1
    private var texAttr = -1
    private var texMatrixLoc = -1
    private var mvpMatrixLoc = -1
    private var cameraTexLoc = -1
    private var lutTexLoc = -1
    private var lutEnabledLoc = -1
    private var lutSizeLoc = -1
    private var peakingEnabledLoc = -1

    private val texMatrix = FloatArray(16)
    @Volatile
    private var mvpMatrix = FloatArray(16)
    private val frameAvailable = AtomicBoolean(false)
    private val awaitingFirstFrameAfterSwitch = AtomicBoolean(false)
    private val pendingLut = AtomicReference<Lut3D?>()
    private val lutDirty = AtomicBoolean(false)

    @Volatile
    private var lutEnabled = true

    @Volatile
    private var focusPeakingEnabled = false

    @Volatile
    private var uploadedLutSize = 0

    @Volatile
    private var viewWidth = 1

    @Volatile
    private var viewHeight = 1

    @Volatile
    private var bufferWidth = 4

    @Volatile
    private var bufferHeight = 3

    @Volatile
    private var sensorOrientation = 90

    @Volatile
    private var displayRotationDeg = 0

    private val quadVertices: FloatBuffer = ByteBuffer
        .allocateDirect(QUAD_COORDS.size * 4)
        .order(ByteOrder.nativeOrder())
        .asFloatBuffer()
        .apply { put(QUAD_COORDS).position(0) }

    private val quadTexCoords: FloatBuffer = ByteBuffer
        .allocateDirect(QUAD_TEX.size * 4)
        .order(ByteOrder.nativeOrder())
        .asFloatBuffer()
        .apply { put(QUAD_TEX).position(0) }

    fun setLut(lut: Lut3D?) {
        pendingLut.set(lut)
        lutDirty.set(true)
        requestRender()
    }

    fun setLutEnabled(enabled: Boolean) {
        lutEnabled = enabled
        requestRender()
    }

    fun setFocusPeakingEnabled(enabled: Boolean) {
        focusPeakingEnabled = enabled
        requestRender()
    }

    /** Returns the active preview surface pair if valid (survives EGL pause/resume). */
    fun currentSurface(): Pair<Surface, SurfaceTexture>? {
        val surface = previewSurface
        val st = surfaceTexture
        return if (surface != null && surface.isValid && st != null) surface to st else null
    }

    /** Marks that a lens switch began; the next incoming frame fires [onFirstFrameAfterSwitch]. */
    fun notifyLensSwitching() {
        awaitingFirstFrameAfterSwitch.set(true)
    }

    fun setPreviewGeometry(
        width: Int,
        height: Int,
        sensorOrientationDeg: Int,
        displayRotationDeg: Int = displayRotationProvider(),
    ) {
        bufferWidth = width.coerceAtLeast(1)
        bufferHeight = height.coerceAtLeast(1)
        sensorOrientation = sensorOrientationDeg
        this.displayRotationDeg = displayRotationDeg
        updateMvpMatrix()
        requestRender()
    }

    override fun onSurfaceCreated(gl: GL10?, config: EGLConfig?) {
        GLES30.glClearColor(0.086f, 0.086f, 0.086f, 1f)
        program = createProgram(VERTEX_SHADER, FRAGMENT_SHADER)
        posAttr = GLES30.glGetAttribLocation(program, "aPos")
        texAttr = GLES30.glGetAttribLocation(program, "aTexCoord")
        texMatrixLoc = GLES30.glGetUniformLocation(program, "uTexMatrix")
        mvpMatrixLoc = GLES30.glGetUniformLocation(program, "uMvpMatrix")
        cameraTexLoc = GLES30.glGetUniformLocation(program, "uCameraTex")
        lutTexLoc = GLES30.glGetUniformLocation(program, "uLut")
        lutEnabledLoc = GLES30.glGetUniformLocation(program, "uLutEnabled")
        lutSizeLoc = GLES30.glGetUniformLocation(program, "uLutSize")
        peakingEnabledLoc = GLES30.glGetUniformLocation(program, "uPeakingEnabled")

        val textures = IntArray(2)
        GLES30.glGenTextures(2, textures, 0)
        oesTextureId = textures[0]
        lutTextureId = textures[1]

        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTextureId)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE)
        GLES30.glTexParameteri(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE)

        // Bind a tiny identity 2×2×2 3D texture so the sampler is always valid.
        uploadIdentityLut()
        lutDirty.set(pendingLut.get() != null)

        // Release any stale surface pair from a previous EGL context.
        previewSurface?.release()
        previewSurface = null
        surfaceTexture?.release()
        surfaceTexture = null

        val st = SurfaceTexture(oesTextureId)
        st.setDefaultBufferSize(bufferWidth, bufferHeight)
        st.setOnFrameAvailableListener {
            frameAvailable.set(true)
            requestRender()
        }
        val surface = Surface(st)
        surfaceTexture = st
        previewSurface = surface
        Matrix.setIdentityM(texMatrix, 0)
        displayRotationDeg = displayRotationProvider()
        updateMvpMatrix()
        onSurfaceReady(surface, st)
    }

    override fun onSurfaceChanged(gl: GL10?, width: Int, height: Int) {
        viewWidth = width.coerceAtLeast(1)
        viewHeight = height.coerceAtLeast(1)
        displayRotationDeg = displayRotationProvider()
        GLES30.glViewport(0, 0, viewWidth, viewHeight)
        updateMvpMatrix()
    }

    override fun onDrawFrame(gl: GL10?) {
        GLES30.glClear(GLES30.GL_COLOR_BUFFER_BIT)
        val st = surfaceTexture ?: return

        if (frameAvailable.compareAndSet(true, false)) {
            try {
                st.updateTexImage()
                st.getTransformMatrix(texMatrix)
                if (awaitingFirstFrameAfterSwitch.compareAndSet(true, false)) {
                    onFirstFrameAfterSwitch()
                }
            } catch (e: Exception) {
                Log.w(TAG, "updateTexImage failed: ${e.message}")
            }
        }

        if (lutDirty.compareAndSet(true, false)) {
            val lut = pendingLut.get()
            if (lut != null) uploadLut(lut) else uploadIdentityLut()
        }

        GLES30.glUseProgram(program)
        GLES30.glUniformMatrix4fv(texMatrixLoc, 1, false, texMatrix, 0)
        GLES30.glUniformMatrix4fv(mvpMatrixLoc, 1, false, mvpMatrix, 0)

        GLES30.glActiveTexture(GLES30.GL_TEXTURE0)
        GLES30.glBindTexture(GLES11Ext.GL_TEXTURE_EXTERNAL_OES, oesTextureId)
        GLES30.glUniform1i(cameraTexLoc, 0)

        GLES30.glActiveTexture(GLES30.GL_TEXTURE1)
        GLES30.glBindTexture(GLES30.GL_TEXTURE_3D, lutTextureId)
        GLES30.glUniform1i(lutTexLoc, 1)

        val applyLut = lutEnabled && uploadedLutSize >= 2 && pendingLut.get() != null
        GLES30.glUniform1i(lutEnabledLoc, if (applyLut) 1 else 0)
        GLES30.glUniform1f(lutSizeLoc, uploadedLutSize.coerceAtLeast(2).toFloat())
        GLES30.glUniform1i(peakingEnabledLoc, if (focusPeakingEnabled) 1 else 0)

        quadVertices.position(0)
        GLES30.glEnableVertexAttribArray(posAttr)
        GLES30.glVertexAttribPointer(posAttr, 2, GLES30.GL_FLOAT, false, 0, quadVertices)

        quadTexCoords.position(0)
        GLES30.glEnableVertexAttribArray(texAttr)
        GLES30.glVertexAttribPointer(texAttr, 2, GLES30.GL_FLOAT, false, 0, quadTexCoords)

        GLES30.glDrawArrays(GLES30.GL_TRIANGLE_STRIP, 0, 4)

        GLES30.glDisableVertexAttribArray(posAttr)
        GLES30.glDisableVertexAttribArray(texAttr)
    }

    /** Releases GL resources; call on the GL thread via `queueEvent` or on teardown. */
    fun release() {
        previewSurface?.release()
        previewSurface = null
        surfaceTexture?.release()
        surfaceTexture = null
        if (oesTextureId != 0 || lutTextureId != 0) {
            GLES30.glDeleteTextures(2, intArrayOf(oesTextureId, lutTextureId), 0)
            oesTextureId = 0
            lutTextureId = 0
        }
        if (program != 0) {
            GLES30.glDeleteProgram(program)
            program = 0
        }
    }

    private fun updateMvpMatrix() {
        mvpMatrix = ExposureMath.computePreviewMvpMatrix(
            bufferWidth = bufferWidth,
            bufferHeight = bufferHeight,
            viewWidth = viewWidth,
            viewHeight = viewHeight,
            sensorOrientationDeg = sensorOrientation,
            displayRotationDeg = displayRotationDeg,
        )
    }

    private fun uploadLut(lut: Lut3D) {
        val buf = ByteBuffer.allocateDirect(lut.rgbBytes.size).apply {
            put(lut.rgbBytes)
            position(0)
        }
        GLES30.glBindTexture(GLES30.GL_TEXTURE_3D, lutTextureId)
        GLES30.glPixelStorei(GLES30.GL_UNPACK_ALIGNMENT, 1)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_MIN_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_MAG_FILTER, GLES30.GL_LINEAR)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_S, GLES30.GL_CLAMP_TO_EDGE)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_T, GLES30.GL_CLAMP_TO_EDGE)
        GLES30.glTexParameteri(GLES30.GL_TEXTURE_3D, GLES30.GL_TEXTURE_WRAP_R, GLES30.GL_CLAMP_TO_EDGE)
        GLES30.glTexImage3D(
            GLES30.GL_TEXTURE_3D,
            0,
            GLES30.GL_RGB8,
            lut.size,
            lut.size,
            lut.size,
            0,
            GLES30.GL_RGB,
            GLES30.GL_UNSIGNED_BYTE,
            buf,
        )
        uploadedLutSize = lut.size
    }

    private fun uploadIdentityLut() {
        val bytes = byteArrayOf(
            0, 0, 0, -1, 0, 0,
            0, -1, 0, -1, -1, 0,
            0, 0, -1, -1, 0, -1,
            0, -1, -1, -1, -1, -1,
        )
        uploadLut(Lut3D(2, bytes))
    }

    private fun createProgram(vertexSrc: String, fragmentSrc: String): Int {
        val vs = compileShader(GLES30.GL_VERTEX_SHADER, vertexSrc)
        val fs = compileShader(GLES30.GL_FRAGMENT_SHADER, fragmentSrc)
        val prog = GLES30.glCreateProgram()
        GLES30.glAttachShader(prog, vs)
        GLES30.glAttachShader(prog, fs)
        GLES30.glLinkProgram(prog)
        val status = IntArray(1)
        GLES30.glGetProgramiv(prog, GLES30.GL_LINK_STATUS, status, 0)
        if (status[0] == 0) {
            val log = GLES30.glGetProgramInfoLog(prog)
            GLES30.glDeleteProgram(prog)
            throw RuntimeException("GL program link failed: $log")
        }
        GLES30.glDeleteShader(vs)
        GLES30.glDeleteShader(fs)
        return prog
    }

    private fun compileShader(type: Int, src: String): Int {
        val shader = GLES30.glCreateShader(type)
        GLES30.glShaderSource(shader, src)
        GLES30.glCompileShader(shader)
        val status = IntArray(1)
        GLES30.glGetShaderiv(shader, GLES30.GL_COMPILE_STATUS, status, 0)
        if (status[0] == 0) {
            val log = GLES30.glGetShaderInfoLog(shader)
            GLES30.glDeleteShader(shader)
            throw RuntimeException("GL shader compile failed: $log")
        }
        return shader
    }

    companion object {
        private const val TAG = "NegsCameraGL"

        private val QUAD_COORDS = floatArrayOf(
            -1f, -1f,
            1f, -1f,
            -1f, 1f,
            1f, 1f,
        )

        private val QUAD_TEX = floatArrayOf(
            0f, 0f,
            1f, 0f,
            0f, 1f,
            1f, 1f,
        )

        private const val VERTEX_SHADER = """#version 300 es
            in vec4 aPos;
            in vec4 aTexCoord;
            uniform mat4 uMvpMatrix;
            uniform mat4 uTexMatrix;
            out vec2 vTexCoord;
            void main() {
                gl_Position = uMvpMatrix * aPos;
                vTexCoord = (uTexMatrix * aTexCoord).xy;
            }
        """

        private const val FRAGMENT_SHADER = """#version 300 es
            #extension GL_OES_EGL_image_external_essl3 : require
            precision mediump float;
            precision mediump sampler3D;
            in vec2 vTexCoord;
            uniform samplerExternalOES uCameraTex;
            uniform sampler3D uLut;
            uniform int uLutEnabled;
            uniform float uLutSize;
            uniform int uPeakingEnabled;
            out vec4 fragColor;

            float luma(vec2 uv) {
                vec3 c = texture(uCameraTex, uv).rgb;
                return dot(c, vec3(0.299, 0.587, 0.114));
            }

            void main() {
                vec2 dx = dFdx(vTexCoord);
                vec2 dy = dFdy(vTexCoord);
                vec3 rgb = clamp(texture(uCameraTex, vTexCoord).rgb, 0.0, 1.0);
                if (uLutEnabled == 1) {
                    vec3 coord = (rgb * (uLutSize - 1.0) + 0.5) / uLutSize;
                    rgb = texture(uLut, coord).rgb;
                }
                if (uPeakingEnabled == 1) {
                    float tl = luma(vTexCoord - dx - dy);
                    float tc = luma(vTexCoord - dy);
                    float tr = luma(vTexCoord + dx - dy);
                    float ml = luma(vTexCoord - dx);
                    float mr = luma(vTexCoord + dx);
                    float bl = luma(vTexCoord - dx + dy);
                    float bc = luma(vTexCoord + dy);
                    float br = luma(vTexCoord + dx + dy);
                    float gx = -tl - 2.0 * ml - bl + tr + 2.0 * mr + br;
                    float gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
                    float edge = sqrt(gx * gx + gy * gy);
                    float peak = smoothstep(0.22, 0.55, edge);
                    rgb = mix(rgb, vec3(1.0, 0.28, 0.20), peak * 0.92);
                }
                fragColor = vec4(rgb, 1.0);
            }
        """
    }
}
