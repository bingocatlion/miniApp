package co.mp.sdk.instrumentation;

import com.android.build.api.instrumentation.AsmClassVisitorFactory;
import com.android.build.api.instrumentation.ClassContext;
import com.android.build.api.instrumentation.ClassData;
import com.android.build.api.instrumentation.InstrumentationParameters;
import org.objectweb.asm.ClassVisitor;
import org.objectweb.asm.MethodVisitor;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.tree.AbstractInsnNode;
import org.objectweb.asm.tree.InsnList;
import org.objectweb.asm.tree.InsnNode;
import org.objectweb.asm.tree.MethodInsnNode;
import org.objectweb.asm.tree.MethodNode;
import org.objectweb.asm.tree.VarInsnNode;

/** Times only the trusted Dimina bridge handler and its successful delivery callback. */
public abstract class DiminaBridgeTimingVisitorFactory implements AsmClassVisitorFactory<InstrumentationParameters.None> {
    private static final String HANDLER = "co.mp.sdk.dimina.MpPlatform$1";
    private static final String CALLBACK = HANDLER + "$1";
    private static final String HANDLER_DESCRIPTOR = "(Lcom/didi/dimina/ui/container/DiminaActivity;"
        + "Ljava/lang/String;Ljava/lang/String;Lorg/json/JSONObject;Lkotlin/jvm/functions/Function1;)"
        + "Lcom/didi/dimina/api/APIResult;";
    private static final String RECORDER = "co/mp/demo/android/Br06Timing";

    /** Matches the qualified adapter classes without instrumenting Dimina itself. */
    @Override public boolean isInstrumentable(ClassData data) {
        return HANDLER.equals(data.getClassName()) || CALLBACK.equals(data.getClassName());
    }

    /** Inserts a monotonic start and a recorder call immediately before the normal return. */
    @Override public ClassVisitor createClassVisitor(ClassContext context, ClassVisitor downstream) {
        boolean handler = HANDLER.equals(context.getCurrentClassData().getClassName());
        String nameToTime = handler ? "handleAction" : "onSuccess";
        String typeToTime = handler ? HANDLER_DESCRIPTOR : "(Lorg/json/JSONObject;)V";
        return new ClassVisitor(Opcodes.ASM9, downstream) {
            private boolean found;

            @Override public MethodVisitor visitMethod(
                int access, String name, String descriptor, String signature, String[] exceptions) {
                MethodVisitor original = super.visitMethod(access, name, descriptor, signature, exceptions);
                if (!nameToTime.equals(name) || !typeToTime.equals(descriptor)) return original;
                found = true;
                return new MethodNode(Opcodes.ASM9, access, name, descriptor, signature, exceptions) {
                    @Override public void visitEnd() {
                        recordWindow(this, handler);
                        accept(original);
                    }
                };
            }

            @Override public void visitEnd() {
                if (!found) throw new IllegalStateException("BR-06 cannot find " + nameToTime + " in the Android adapter");
                super.visitEnd();
            }
        };
    }

    /** Preserves the original return value while passing the observation to the fixture. */
    private static void recordWindow(MethodNode method, boolean handler) {
        int started = method.maxLocals;
        method.maxLocals += 2;
        InsnList entry = new InsnList();
        entry.add(new MethodInsnNode(Opcodes.INVOKESTATIC, "java/lang/System", "nanoTime", "()J", false));
        entry.add(new VarInsnNode(Opcodes.LSTORE, started));
        method.instructions.insert(entry);
        int returns = 0;
        for (AbstractInsnNode instruction : method.instructions.toArray()) {
            if (instruction.getOpcode() != (handler ? Opcodes.ARETURN : Opcodes.RETURN)) continue;
            InsnList observation = new InsnList();
            observation.add(new InsnNode(handler ? Opcodes.ICONST_0 : Opcodes.ICONST_1));
            observation.add(new VarInsnNode(Opcodes.LLOAD, started));
            observation.add(new MethodInsnNode(Opcodes.INVOKESTATIC, RECORDER, "record", "(IJ)V", false));
            method.instructions.insertBefore(instruction, observation);
            returns++;
        }
        if (returns == 0) throw new IllegalStateException("BR-06 found no adapter return to time");
    }
}
