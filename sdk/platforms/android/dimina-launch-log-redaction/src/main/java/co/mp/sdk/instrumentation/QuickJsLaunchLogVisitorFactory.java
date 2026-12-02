package co.mp.sdk.instrumentation;

import com.android.build.api.instrumentation.AsmClassVisitorFactory;
import com.android.build.api.instrumentation.ClassContext;
import com.android.build.api.instrumentation.ClassData;
import com.android.build.api.instrumentation.InstrumentationParameters;
import org.objectweb.asm.ClassVisitor;
import org.objectweb.asm.MethodVisitor;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.tree.AbstractInsnNode;
import org.objectweb.asm.tree.InsnNode;
import org.objectweb.asm.tree.InvokeDynamicInsnNode;
import org.objectweb.asm.tree.MethodInsnNode;
import org.objectweb.asm.tree.MethodNode;

/** Audits and removes the single credential-bearing debug call in Dimina 1.8.0. */
public abstract class QuickJsLaunchLogVisitorFactory implements AsmClassVisitorFactory<InstrumentationParameters.None> {
    private static final String ENGINE = "com.didi.dimina.engine.qjs.QuickJSEngine";
    private static final String PUBLISH = "publishFromJS";
    private static final String PUBLISH_DESCRIPTOR = "(Ljava/lang/String;Lorg/json/JSONObject;)V";
    private static final String LOG_RECIPE = "Received publish from JavaScript: id=\u0001, message=\u0001";

    /** Limits instrumentation to the Dimina QuickJS engine. */
    @Override public boolean isInstrumentable(ClassData data) {
        return ENGINE.equals(data.getClassName());
    }

    /** Lets unrelated methods pass through and verifies the pinned native entry still exists. */
    @Override public ClassVisitor createClassVisitor(ClassContext context, ClassVisitor downstream) {
        return new ClassVisitor(Opcodes.ASM9, downstream) {
            private boolean foundPublish;

            @Override public MethodVisitor visitMethod(
                int access, String name, String descriptor, String signature, String[] exceptions) {
                MethodVisitor downstreamMethod = super.visitMethod(access, name, descriptor, signature, exceptions);
                if (!PUBLISH.equals(name) || !PUBLISH_DESCRIPTOR.equals(descriptor)) {
                    return downstreamMethod;
                }
                foundPublish = true;
                return new MethodNode(Opcodes.ASM9, access, name, descriptor, signature, exceptions) {
                    @Override public void visitEnd() {
                        removePayloadLog(this);
                        accept(downstreamMethod);
                    }
                };
            }

            @Override public void visitEnd() {
                if (!foundPublish) throw unexpectedBytecode();
                super.visitEnd();
            }
        };
    }

    /** Drops the message inputs and tag with the same net stack effect as the discarded log call. */
    private static void removePayloadLog(MethodNode method) {
        int removed = 0;
        for (AbstractInsnNode instruction : method.instructions.toArray()) {
            if (!(instruction instanceof InvokeDynamicInsnNode concat) || !isPayloadFormatting(concat)) continue;
            AbstractInsnNode log = nextOpcode(concat);
            AbstractInsnNode pop = nextOpcode(log);
            if (!(log instanceof MethodInsnNode call)
                || call.getOpcode() != Opcodes.INVOKESTATIC
                || !"android/util/Log".equals(call.owner) || !"d".equals(call.name)
                || !"(Ljava/lang/String;Ljava/lang/String;)I".equals(call.desc)
                || pop == null || pop.getOpcode() != Opcodes.POP) {
                throw unexpectedBytecode();
            }
            method.instructions.set(concat, new InsnNode(Opcodes.POP2));
            method.instructions.set(log, new InsnNode(Opcodes.POP));
            method.instructions.remove(pop);
            removed++;
        }
        if (removed != 1) throw unexpectedBytecode();
    }

    /** Matches the published Kotlin concatenation of the original JSON debug payload. */
    private static boolean isPayloadFormatting(InvokeDynamicInsnNode concat) {
        return "makeConcatWithConstants".equals(concat.name)
            && "(Ljava/lang/String;Lorg/json/JSONObject;)Ljava/lang/String;".equals(concat.desc)
            && "java/lang/invoke/StringConcatFactory".equals(concat.bsm.getOwner())
            && concat.bsmArgs.length == 1 && LOG_RECIPE.equals(concat.bsmArgs[0]);
    }

    /** Skips line numbers, frames and labels between instructions. */
    private static AbstractInsnNode nextOpcode(AbstractInsnNode current) {
        AbstractInsnNode next = current == null ? null : current.getNext();
        while (next != null && next.getOpcode() < 0) next = next.getNext();
        return next;
    }

    /** Stops packaging until a changed Dimina bytecode layout is audited. */
    private static IllegalStateException unexpectedBytecode() {
        return new IllegalStateException("Unexpected Dimina QuickJSEngine.publishFromJS logging bytecode. "
            + "Review the launch log transform for the resolved Dimina version.");
    }
}
